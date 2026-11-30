//! `default.meetings`: the current or next joinable meeting, and a popup with
//! today's and tomorrow's events. Read-only: nothing is stored or sent.

use super::*;
use crate::config;
use crate::poll::Poller;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

mod links;
mod model;

use model::{Auth, MeetingEvent};

/// Swift's 15 s clock; events are re-read every second tick (30 s).
const TICK: Duration = Duration::from_secs(15);
const FETCH_EVERY: Duration = Duration::from_secs(30);
const SECONDARY: f64 = 0.55;
const TERTIARY: f64 = 0.25;

#[derive(Clone, Debug, PartialEq)]
struct Row {
    event: MeetingEvent,
    time: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    auth: Auth,
    selected: Option<MeetingEvent>,
    status: String,
    today: Vec<Row>,
    tomorrow: Vec<Row>,
}

struct MeetingsWidget {
    state: Shared<State>,
    title_max: usize,
    dirty: Arc<AtomicBool>,
    #[cfg(target_os = "macos")]
    _observers: mac::Observers,
    poller: Arc<Poller>,
}

pub fn create(cfg: &Table, _root: &Config) -> Box<dyn Widget> {
    let state = Shared::new(State::default());
    let dirty = Arc::new(AtomicBool::new(true));
    let slot: Arc<OnceLock<Weak<Poller>>> = Arc::new(OnceLock::new());
    let poller = {
        let state = state.clone();
        let mut tick = job(dirty.clone(), slot.clone());
        Arc::new(Poller::spawn(
            "meetings",
            || TICK,
            move || {
                if let Some(s) = tick() {
                    state.set(s);
                }
            },
        ))
    };
    let _ = slot.set(Arc::downgrade(&poller));
    Box::new(MeetingsWidget {
        state,
        title_max: model::title_max_length(config::get_i64(cfg, "title-max-length")),
        #[cfg(target_os = "macos")]
        _observers: mac::Observers::new(dirty.clone(), Arc::downgrade(&poller)),
        dirty,
        poller,
    })
}

#[cfg(not(target_os = "macos"))]
fn job(_: Arc<AtomicBool>, _: Arc<OnceLock<Weak<Poller>>>) -> impl FnMut() -> Option<State> + Send + 'static {
    || None
}

#[cfg(target_os = "macos")]
fn job(dirty: Arc<AtomicBool>, slot: Arc<OnceLock<Weak<Poller>>>) -> impl FnMut() -> Option<State> + Send + 'static {
    let mut j = mac::Job::new(dirty, slot);
    move || objc2::rc::autoreleasepool(|_| j.run())
}

impl MeetingsWidget {
    fn refresh(&self) {
        self.dirty.store(true, Ordering::Release);
        self.poller.poke();
    }
}

impl Widget for MeetingsWidget {
    fn view(&self, cx: &Ctx) -> Node {
        let s = self.state.lock();
        let content =
            widget_content(s.selected.as_ref(), s.auth, &s.status, self.title_max, cx.theme.foreground_outside);
        bar_item(content, cx).popup_on_tap()
    }

    fn popup(&self, _cx: &Ctx) -> Option<Node> {
        let s = self.state.lock();
        Some(popup_content(s.auth, &s.today, &s.tomorrow))
    }

    fn on_action(&mut self, name: &str, arg: &Arg) {
        if name == "join" {
            if let Some(link) = links::validated_link(arg.str()) {
                links::join(&link, &mut |url| {
                    crate::sys::open_url(url);
                    true
                });
            }
        }
    }

    fn popup_visibility(&mut self, open: bool) {
        if open {
            self.refresh();
        }
    }
}

// MARK: views

fn empty_state(auth: Auth) -> (&'static str, &'static str) {
    match auth {
        Auth::Denied | Auth::Restricted => ("calendar.badge.exclamationmark", "Calendar access"),
        Auth::Requesting => ("calendar.badge.clock", "Loading meetings"),
        Auth::NotDetermined | Auth::Granted => ("calendar", "No meetings"),
    }
}

/// Swift `MeetingsWidgetContent`.
fn widget_content(meeting: Option<&MeetingEvent>, auth: Auth, status: &str, title_max: usize, fg: Color) -> Node {
    let row = match meeting.and_then(|m| m.link.as_ref().map(|l| (m, l))) {
        Some((m, link)) => hstack(
            6.0,
            vec![
                symbol(link.service.symbol()).size(11.0).weight(Weight::Semibold).color(link.service.tint()),
                text(model::truncated_title(m.display_title(), title_max)).weight(Weight::Semibold),
                text(status).size(11.0).mono_digits().color(fg.opacity(SECONDARY)),
            ],
        ),
        None => {
            let (icon, title) = empty_state(auth);
            hstack(6.0, vec![symbol(icon).size(11.0).weight(Weight::Semibold), text(title).weight(Weight::Semibold)])
        }
    };
    row.color(fg).tooltip("Open meeting schedule")
}

/// Swift `MeetingsPopupContent`.
fn popup_content(auth: Auth, today: &[Row], tomorrow: &[Row]) -> Node {
    let content = match auth {
        Auth::NotDetermined | Auth::Requesting => popup_state(
            "calendar.badge.clock",
            "Requesting calendar access",
            "Barik Enhanced needs Calendar access to find your meetings.",
        ),
        Auth::Denied => popup_state(
            "calendar.badge.exclamationmark",
            "Calendar access is off",
            "Allow Barik Enhanced to read Calendar in System Settings.",
        ),
        Auth::Restricted => popup_state(
            "calendar.badge.exclamationmark",
            "Calendar access is restricted",
            "This Mac does not currently allow calendar access.",
        ),
        Auth::Granted if today.is_empty() && tomorrow.is_empty() => popup_state(
            "calendar",
            "No events today or tomorrow",
            "New calendar events will appear here automatically.",
        ),
        Auth::Granted => schedule(today, tomorrow),
    };
    vstack(
        18.0,
        vec![
            hstack(
                8.0,
                vec![
                    symbol("calendar.badge.clock").color(Color::BLUE),
                    text("Meetings").size(15.0).weight(Weight::Semibold),
                ],
            ),
            content,
        ],
    )
    .align(Align::Start)
    .width(340.0)
    .pad(24.0)
    .color(Color::WHITE)
}

/// The Swift state view shows a small spinner while requesting; there is
/// no spinner node, so the state's symbol stands in for it.
fn popup_state(icon: &str, title: &str, message: &str) -> Node {
    vstack(
        10.0,
        vec![
            symbol(icon).size(24.0).color(Color::WHITE.opacity(SECONDARY)),
            text(title).weight(Weight::Semibold),
            text(message).size(12.0).lines(0).text_align(Align::Center).color(Color::WHITE.opacity(SECONDARY)),
        ],
    )
    .fill_w(Align::Center)
    .pad_v(24.0)
}

fn schedule(today: &[Row], tomorrow: &[Row]) -> Node {
    let sections = vstack(18.0, vec![section("Today", today), section("Tomorrow", tomorrow)]).align(Align::Start);
    let events = today.len() + tomorrow.len();
    let sections_count = usize::from(!today.is_empty()) + usize::from(!tomorrow.is_empty());
    if events * 60 + sections_count * 28 > 420 {
        sections.scroll("meetings-schedule", 420.0)
    } else {
        sections
    }
}

fn section(title: &str, rows: &[Row]) -> Node {
    if rows.is_empty() {
        return Node::Empty;
    }
    let mut children =
        vec![text(title.to_uppercase()).size(10.0).weight(Weight::Semibold).color(Color::WHITE.opacity(SECONDARY))];
    children.extend(rows.iter().map(event_row));
    vstack(8.0, children).align(Align::Start)
}

fn event_row(r: &Row) -> Node {
    let e = &r.event;
    let (icon, tint) = e.link.as_ref().map_or(("calendar", Color::GRAY), |l| (l.service.symbol(), l.service.tint()));
    let trailing = match &e.link {
        Some(l) => text("Join")
            .size(10.0)
            .weight(Weight::Semibold)
            .color(Color::WHITE)
            .pad_edges(3.0, 8.0, 3.0, 8.0)
            .bg(l.service.tint(), Shape::Rounded(5.0))
            .tooltip(format!("Join {}", e.display_title()))
            .msg("join", Arg::Str(l.url.clone())),
        None => text("No link").size(10.0).color(Color::WHITE.opacity(TERTIARY)),
    };
    hstack(
        10.0,
        vec![
            symbol(icon).size(12.0).weight(Weight::Semibold).color(tint).width(20.0),
            vstack(
                2.0,
                vec![
                    text(e.display_title()).weight(Weight::Semibold),
                    text(&r.time).size(10.0).color(Color::WHITE.opacity(SECONDARY)),
                ],
            )
            .align(Align::Start),
            Node::Spacer(8.0),
            trailing,
        ],
    )
    .pad(10.0)
    .bg(Color::WHITE.opacity(0.07), Shape::Rounded(8.0))
}

#[cfg(target_os = "macos")]
mod mac {
    use super::model::{self, Auth, MeetingEvent, StatusKind};
    use super::{Row, State, FETCH_EVERY};
    use crate::poll::Poller;
    use crate::widgets::calendar::mac::{self as ek, Access, Store};
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_event_kit::EKEventStoreChangedNotification;
    use objc2_foundation::{
        NSCalendarDayChangedNotification, NSDate, NSDateFormatter, NSDateIntervalFormatter,
        NSDateIntervalFormatterStyle, NSNotification, NSNotificationCenter, NSObjectProtocol,
        NSRelativeDateTimeFormatter, NSRelativeDateTimeFormatterStyle, NSRelativeDateTimeFormatterUnitsStyle,
    };
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, OnceLock, Weak};
    use std::time::Instant;

    pub struct Job {
        store: Store,
        dirty: Arc<AtomicBool>,
        requesting: Arc<AtomicBool>,
        slot: Arc<OnceLock<Weak<Poller>>>,
        last_fetch: Option<Instant>,
        snapshots: Vec<MeetingEvent>,
        time: Retained<NSDateFormatter>,
        day_time: Retained<NSDateFormatter>,
        interval: Retained<NSDateIntervalFormatter>,
    }

    impl Job {
        pub fn new(dirty: Arc<AtomicBool>, slot: Arc<OnceLock<Weak<Poller>>>) -> Job {
            let interval = NSDateIntervalFormatter::new();
            interval.setDateStyle(NSDateIntervalFormatterStyle::NoStyle);
            interval.setTimeStyle(NSDateIntervalFormatterStyle::ShortStyle);
            Job {
                store: Store::new(),
                dirty,
                requesting: Arc::new(AtomicBool::new(false)),
                slot,
                last_fetch: None,
                snapshots: Vec::new(),
                time: ek::template_formatter("j:mm", None),
                day_time: ek::template_formatter("EEE j:mm", None),
                interval,
            }
        }

        pub fn run(&mut self) -> Option<State> {
            match ek::access() {
                Access::Granted => {}
                Access::NotDetermined => {
                    self.request_access();
                    return Some(State { auth: Auth::Requesting, ..State::default() });
                }
                Access::Denied => return Some(State { auth: Auth::Denied, ..State::default() }),
                Access::Restricted => return Some(State { auth: Auth::Restricted, ..State::default() }),
            }
            let now = ek::now();
            let bounds = ek::day_bounds(now)?;
            let due = self.last_fetch.is_none_or(|t| t.elapsed() >= FETCH_EVERY);
            if self.dirty.swap(false, Ordering::AcqRel) || due {
                self.last_fetch = Some(Instant::now());
                self.snapshots = self
                    .store
                    .events(bounds.start_of_today, bounds.start_of_day_after, true)
                    .iter()
                    .map(MeetingEvent::from_raw)
                    .collect();
            }
            let schedule = model::schedule(&self.snapshots, now, &bounds);
            let status = schedule.selected.as_ref().map(|m| self.status(m, now, &bounds)).unwrap_or_default();
            let row = |e: MeetingEvent| {
                let time = if e.all_day {
                    "All day".to_owned()
                } else {
                    let (a, b) =
                        (NSDate::dateWithTimeIntervalSince1970(e.start), NSDate::dateWithTimeIntervalSince1970(e.end));
                    self.interval.stringFromDate_toDate(&a, &b).to_string()
                };
                Row { event: e, time }
            };
            Some(State {
                auth: Auth::Granted,
                selected: schedule.selected,
                status,
                today: schedule.today.into_iter().map(row).collect(),
                tomorrow: schedule.tomorrow.into_iter().map(row).collect(),
            })
        }

        fn status(&self, m: &MeetingEvent, now: f64, bounds: &crate::widgets::calendar::logic::DayBounds) -> String {
            match model::status_kind(m, now, bounds) {
                StatusKind::Now => "Now".to_owned(),
                StatusKind::Relative => {
                    let f = NSRelativeDateTimeFormatter::new();
                    f.setDateTimeStyle(NSRelativeDateTimeFormatterStyle::Numeric);
                    f.setUnitsStyle(NSRelativeDateTimeFormatterUnitsStyle::Abbreviated);
                    let (start, now) =
                        (NSDate::dateWithTimeIntervalSince1970(m.start), NSDate::dateWithTimeIntervalSince1970(now));
                    f.localizedStringForDate_relativeToDate(&start, &now).to_string()
                }
                StatusKind::Time => ek::format(&self.time, m.start),
                StatusKind::DayAndTime => ek::format(&self.day_time, m.start),
            }
        }

        fn request_access(&self) {
            if self.requesting.swap(true, Ordering::AcqRel) {
                return;
            }
            let (requesting, dirty, slot) = (self.requesting.clone(), self.dirty.clone(), self.slot.clone());
            self.store.request_full_access(move || {
                requesting.store(false, Ordering::Release);
                dirty.store(true, Ordering::Release);
                if let Some(p) = slot.get().and_then(Weak::upgrade) {
                    p.poke();
                }
            });
        }
    }

    /// `EKEventStoreChanged` and `NSCalendarDayChanged` observers that
    /// trigger a refetch; removed when the widget goes away.
    pub struct Observers(Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>);

    impl Observers {
        pub fn new(dirty: Arc<AtomicBool>, poller: Weak<Poller>) -> Observers {
            let center = NSNotificationCenter::defaultCenter();
            let names = unsafe { [EKEventStoreChangedNotification, NSCalendarDayChangedNotification] };
            let tokens = names
                .into_iter()
                .map(|name| {
                    let (dirty, poller) = (dirty.clone(), poller.clone());
                    let block = RcBlock::new(move |_: NonNull<NSNotification>| {
                        dirty.store(true, Ordering::Release);
                        if let Some(p) = poller.upgrade() {
                            p.poke();
                        }
                    });
                    // SAFETY: the block only touches thread-safe atomics and the poller handle.
                    unsafe { center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block) }
                })
                .collect();
            Observers(tokens)
        }
    }

    impl Drop for Observers {
        fn drop(&mut self) {
            let center = NSNotificationCenter::defaultCenter();
            for token in &self.0 {
                unsafe { center.removeObserver(token.as_ref()) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::links::{MeetingLink, Service};
    use super::*;
    use crate::ui::tests::FakeMeasure;
    use crate::ui::{render, Draw, Scene, ScrollOffsets, Size};

    const NOW: f64 = 2_000_000_000.0;

    fn scene(n: &Node) -> Scene {
        render(n, &FakeMeasure, Size::new(INF, INF), &ScrollOffsets::new(), Color::WHITE)
    }

    fn texts(s: &Scene) -> Vec<String> {
        s.draws.iter().filter_map(|d| if let Draw::Text { text, .. } = d { Some(text.clone()) } else { None }).collect()
    }

    fn meeting(id: &str, title: &str, start: f64, end: f64, link: Option<(&str, Service)>) -> MeetingEvent {
        MeetingEvent {
            id: id.into(),
            title: title.into(),
            start: NOW + start,
            end: NOW + end,
            all_day: false,
            cancelled: false,
            link: link.map(|(url, service)| MeetingLink { url: url.into(), service }),
        }
    }

    fn row(e: MeetingEvent, time: &str) -> Row {
        Row { event: e, time: time.into() }
    }

    const MEET: Option<(&str, Service)> = Some(("https://meet.google.com/abc-defg-hij", Service::GoogleMeet));

    #[test]
    fn widget_renders_truncated_meeting_and_status() {
        let joinable = meeting("joinable", "Weekly design review with a deliberately long title", 1200.0, 4800.0, MEET);
        let s = scene(&widget_content(Some(&joinable), Auth::Granted, "in 20 min.", 24, Color::WHITE));
        assert_eq!(texts(&s), ["Weekly design review wi…", "in 20 min."]);
        assert!(s.size.w > 40.0 && s.size.h > 10.0);
        let symbols: Vec<(String, Color)> = s
            .draws
            .iter()
            .filter_map(|d| if let Draw::Symbol { name, color, .. } = d { Some((name.clone(), *color)) } else { None })
            .collect();
        assert_eq!(symbols, [("video.fill".to_string(), Color::GREEN)]);
        assert_eq!(s.tooltips[0].text, "Open meeting schedule");
    }

    #[test]
    fn widget_empty_states_follow_authorization() {
        let title = |auth| texts(&scene(&widget_content(None, auth, "", 32, Color::WHITE)));
        assert_eq!(title(Auth::Denied), ["Calendar access"]);
        assert_eq!(title(Auth::Restricted), ["Calendar access"]);
        assert_eq!(title(Auth::Requesting), ["Loading meetings"]);
        assert_eq!(title(Auth::Granted), ["No meetings"]);
        assert_eq!(title(Auth::NotDetermined), ["No meetings"]);
    }

    #[test]
    fn popup_renders_schedule_with_join_and_fallback() {
        let today = vec![
            row(meeting("joinable", "Weekly design review", 1200.0, 4800.0, MEET), "9:20 – 10:20 AM"),
            row(meeting("linkless", "Focus time", 7200.0, 10800.0, None), "11:00 AM – 12:00 PM"),
        ];
        let tomorrow = vec![row(
            meeting(
                "tomorrow",
                "Customer check-in",
                36000.0,
                39600.0,
                Some(("https://zoom.us/j/987654321", Service::Zoom)),
            ),
            "7:00 – 8:00 PM",
        )];
        let s = scene(&popup_content(Auth::Granted, &today, &tomorrow));
        assert_eq!(
            texts(&s),
            [
                "Meetings",
                "TODAY",
                "Weekly design review",
                "9:20 – 10:20 AM",
                "Join",
                "Focus time",
                "11:00 AM – 12:00 PM",
                "No link",
                "TOMORROW",
                "Customer check-in",
                "7:00 – 8:00 PM",
                "Join",
            ]
        );
        assert_eq!(s.size.w, 388.0);
        let joins: Vec<&Action> = s.hits.iter().map(|h| &h.action).collect();
        assert_eq!(
            joins,
            [
                &Action::Msg("join", Arg::Str("https://meet.google.com/abc-defg-hij".into())),
                &Action::Msg("join", Arg::Str("https://zoom.us/j/987654321".into())),
            ]
        );
        assert!(s.scrolls.is_empty());
    }

    #[test]
    fn popup_permission_and_empty_states() {
        let t = texts(&scene(&popup_content(Auth::Denied, &[], &[])));
        assert_eq!(
            t,
            ["Meetings", "Calendar access is off", "Allow Barik Enhanced to read Calendar in System Settings."]
        );
        let t = texts(&scene(&popup_content(Auth::Granted, &[], &[])));
        assert_eq!(t[1], "No events today or tomorrow");
        let t = texts(&scene(&popup_content(Auth::Requesting, &[], &[])));
        assert_eq!(t[1], "Requesting calendar access");
    }

    #[test]
    fn long_schedule_scrolls_at_420() {
        let rows: Vec<Row> = (0..7).map(|i| row(meeting(&i.to_string(), "M", 0.0, 60.0, None), "t")).collect();
        // 7 * 60 + 28 = 448 > 420
        let s = scene(&popup_content(Auth::Granted, &rows, &[]));
        assert_eq!(s.scrolls.len(), 1);
        let s = scene(&popup_content(Auth::Granted, &rows[..6], &[]));
        assert!(s.scrolls.is_empty());
    }

    #[test]
    fn meetings_sources_contain_no_network_or_persistence_client() {
        let sources = [include_str!("mod.rs"), include_str!("links.rs"), include_str!("model.rs")];
        // Built from pieces so this test does not match itself.
        let forbidden = [
            ["ur", "eq"].concat(),
            ["std::", "net"].concat(),
            ["std::", "fs"].concat(),
            ["File", "::"].concat(),
            ["rusq", "lite"].concat(),
            ["defaults", "_set"].concat(),
            ["defaults", "_get"].concat(),
            ["edit", "_value"].concat(),
            ["cmd", "::"].concat(),
        ];
        for src in sources {
            for f in &forbidden {
                assert!(!src.contains(f.as_str()), "meetings source uses {f}");
            }
        }
    }
}
