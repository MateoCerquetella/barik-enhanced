//! Swift `MeetingModels`, `MeetingSelector`, `MeetingsWidgetSettings` and the
//! schedule/status rules of `MeetingsManager` / `MeetingsWidgetContent`.

use super::links::{self, MeetingLink};
use crate::widgets::calendar::logic::{DayBounds, RawEvent};

#[derive(Clone, Debug, PartialEq)]
pub struct MeetingEvent {
    pub id: String,
    pub title: String,
    pub start: f64,
    pub end: f64,
    pub all_day: bool,
    pub cancelled: bool,
    pub link: Option<MeetingLink>,
}

impl MeetingEvent {
    pub fn is_active(&self, now: f64) -> bool {
        self.start <= now && now < self.end
    }

    pub fn display_title(&self) -> &str {
        if self.title.is_empty() {
            "Untitled event"
        } else {
            &self.title
        }
    }

    /// Swift `snapshot(from:)`.
    pub fn from_raw(e: &RawEvent) -> MeetingEvent {
        MeetingEvent {
            id: e.id.clone(),
            title: e.title.trim().to_owned(),
            start: e.start,
            end: e.end,
            all_day: e.all_day,
            cancelled: e.cancelled,
            link: links::detect(e.url.as_deref(), e.location.as_deref(), e.notes.as_deref()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Auth {
    #[default]
    NotDetermined,
    Requesting,
    Granted,
    Denied,
    Restricted,
}

fn stable_order(a: &MeetingEvent, b: &MeetingEvent) -> std::cmp::Ordering {
    a.start.total_cmp(&b.start).then(a.end.total_cmp(&b.end)).then_with(|| a.id.cmp(&b.id))
}

pub fn chronological(mut events: Vec<MeetingEvent>) -> Vec<MeetingEvent> {
    events.sort_by(stable_order);
    events
}

/// The active joinable meeting, else the next one starting by `horizon`.
pub fn current_or_next(events: &[MeetingEvent], now: f64, horizon: f64) -> Option<MeetingEvent> {
    let mut eligible: Vec<&MeetingEvent> = events
        .iter()
        .filter(|e| !e.all_day && !e.cancelled && e.link.is_some() && e.end > now && e.start <= horizon)
        .collect();
    eligible.sort_by(|a, b| stable_order(a, b));
    eligible.iter().find(|e| e.is_active(now)).or_else(|| eligible.iter().find(|e| e.start > now)).map(|e| (*e).clone())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schedule {
    pub selected: Option<MeetingEvent>,
    pub today: Vec<MeetingEvent>,
    pub tomorrow: Vec<MeetingEvent>,
}

/// Swift `fetchEvents` after the EventKit query.
pub fn schedule(snapshots: &[MeetingEvent], now: f64, d: &DayBounds) -> Schedule {
    let remaining: Vec<&MeetingEvent> =
        snapshots.iter().filter(|e| !e.cancelled && e.end > now && e.start < d.start_of_day_after).collect();
    let in_day = |from: f64, to: f64| {
        chronological(remaining.iter().filter(|e| e.start >= from && e.start < to).map(|e| (*e).clone()).collect())
    };
    Schedule {
        today: in_day(d.start_of_today, d.start_of_tomorrow),
        tomorrow: in_day(d.start_of_tomorrow, d.start_of_day_after),
        selected: current_or_next(snapshots, now, d.start_of_day_after - 0.001),
    }
}

/// Which formatter the compact status uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Now,
    /// `RelativeDateTimeFormatter`, within the next hour.
    Relative,
    /// `j:mm`, later today.
    Time,
    /// `EEE j:mm`.
    DayAndTime,
}

pub fn status_kind(m: &MeetingEvent, now: f64, d: &DayBounds) -> StatusKind {
    if m.is_active(now) {
        return StatusKind::Now;
    }
    let interval = m.start - now;
    if interval > 0.0 && interval <= 3600.0 {
        StatusKind::Relative
    } else if m.start >= d.start_of_today && m.start < d.start_of_tomorrow {
        StatusKind::Time
    } else {
        StatusKind::DayAndTime
    }
}

pub const DEFAULT_TITLE_MAX: i64 = 32;

/// `title-max-length`, clamped to 8...80.
pub fn title_max_length(configured: Option<i64>) -> usize {
    configured.unwrap_or(DEFAULT_TITLE_MAX).clamp(8, 80) as usize
}

pub fn truncated_title(title: &str, max: usize) -> String {
    if title.chars().count() <= max {
        return title.to_owned();
    }
    let mut s: String = title.chars().take(max - 1).collect();
    s.push('…');
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::meetings::links::Service;

    const NOW: f64 = 2_000_000_000.0;
    const M: f64 = 60.0;
    const HOUR: f64 = 3600.0;

    struct Ev {
        id: &'static str,
        start: f64,
        end: f64,
        all_day: bool,
        cancelled: bool,
        link: bool,
    }

    fn ev(id: &'static str, start: f64, end: f64) -> Ev {
        Ev { id, start, end, all_day: false, cancelled: false, link: true }
    }

    impl Ev {
        fn build(self) -> MeetingEvent {
            MeetingEvent {
                id: self.id.into(),
                title: self.id.into(),
                start: NOW + self.start,
                end: NOW + self.end,
                all_day: self.all_day,
                cancelled: self.cancelled,
                link: self.link.then(|| MeetingLink {
                    url: "https://meet.google.com/abc-defg-hij".into(),
                    service: Service::GoogleMeet,
                }),
            }
        }
    }

    fn select(events: Vec<Ev>) -> Option<String> {
        let events: Vec<MeetingEvent> = events.into_iter().map(Ev::build).collect();
        current_or_next(&events, NOW, NOW + 48.0 * HOUR).map(|e| e.id)
    }

    #[test]
    fn active_meeting_wins_over_earlier_future_meeting() {
        let selected = select(vec![ev("future", 5.0 * M, 35.0 * M), ev("active", -15.0 * M, 45.0 * M)]);
        assert_eq!(selected.as_deref(), Some("active"));
    }

    #[test]
    fn earliest_upcoming_meeting_is_selected_regardless_of_input_order() {
        let selected = select(vec![ev("later", 60.0 * M, 90.0 * M), ev("earlier", 10.0 * M, 40.0 * M)]);
        assert_eq!(selected.as_deref(), Some("earlier"));
    }

    #[test]
    fn selection_excludes_ineligible_events() {
        let selected = select(vec![
            Ev { all_day: true, ..ev("all-day", 5.0 * M, 2.0 * HOUR) },
            Ev { cancelled: true, ..ev("cancelled", 10.0 * M, 40.0 * M) },
            ev("ended", -HOUR, 0.0),
            Ev { link: false, ..ev("linkless", 15.0 * M, 45.0 * M) },
            ev("beyond", 49.0 * HOUR, 50.0 * HOUR),
            ev("valid", 30.0 * M, 60.0 * M),
        ]);
        assert_eq!(selected.as_deref(), Some("valid"));
    }

    #[test]
    fn boundary_at_start_is_active_and_boundary_at_end_is_excluded() {
        let selected = select(vec![ev("ending-now", -30.0 * M, 0.0), ev("starting-now", 0.0, 30.0 * M)]);
        assert_eq!(selected.as_deref(), Some("starting-now"));
    }

    #[test]
    fn meeting_starting_at_horizon_is_included() {
        let selected = select(vec![ev("horizon", 48.0 * HOUR, 48.0 * HOUR + 30.0 * M)]);
        assert_eq!(selected.as_deref(), Some("horizon"));
    }

    #[test]
    fn simultaneous_meetings_use_end_then_identifier_for_stable_order() {
        let events = vec![ev("a", 10.0 * M, 60.0 * M), ev("z", 10.0 * M, 40.0 * M), ev("b", 10.0 * M, 40.0 * M)];
        let ids: Vec<String> =
            chronological(events.into_iter().map(Ev::build).collect()).into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["b", "z", "a"]);
    }

    fn bounds() -> DayBounds {
        // NOW is 03:33:20 UTC; pretend the local day started at 00:00 UTC.
        let day0 = NOW - (NOW % 86400.0);
        DayBounds {
            start_of_today: day0,
            start_of_tomorrow: day0 + 86400.0,
            start_of_day_after: day0 + 2.0 * 86400.0,
            end_of_today: day0 + 86399.0,
            end_of_tomorrow: day0 + 2.0 * 86400.0 - 1.0,
        }
    }

    #[test]
    fn schedule_splits_days_and_drops_cancelled_and_ended() {
        let d = bounds();
        let events: Vec<MeetingEvent> = vec![
            ev("today", HOUR, 2.0 * HOUR),
            Ev { cancelled: true, ..ev("cancelled", HOUR, 2.0 * HOUR) },
            ev("ended", -2.0 * HOUR, -HOUR),
            Ev { link: false, ..ev("linkless", 30.0 * M, 40.0 * M) },
            ev("tomorrow", 30.0 * HOUR, 31.0 * HOUR),
            ev("day-after", 50.0 * HOUR, 51.0 * HOUR),
        ]
        .into_iter()
        .map(Ev::build)
        .collect();
        let s = schedule(&events, NOW, &d);
        let ids = |v: &[MeetingEvent]| v.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&s.today), ["linkless", "today"]);
        assert_eq!(ids(&s.tomorrow), ["tomorrow"]);
        assert_eq!(s.selected.unwrap().id, "today");
    }

    #[test]
    fn status_kinds() {
        let d = bounds();
        let kind = |start: f64, end: f64| status_kind(&ev("x", start, end).build(), NOW, &d);
        assert_eq!(kind(-10.0 * M, 20.0 * M), StatusKind::Now);
        assert_eq!(kind(20.0 * M, 80.0 * M), StatusKind::Relative);
        assert_eq!(kind(60.0 * M, 90.0 * M), StatusKind::Relative);
        assert_eq!(kind(61.0 * M, 90.0 * M), StatusKind::Time);
        assert_eq!(kind(30.0 * HOUR, 31.0 * HOUR), StatusKind::DayAndTime);
    }

    #[test]
    fn title_maximum_length_defaults_and_clamps() {
        assert_eq!(title_max_length(None), 32);
        assert_eq!(title_max_length(Some(-10)), 8);
        assert_eq!(title_max_length(Some(400)), 80);
    }

    #[test]
    fn truncated_title_includes_ellipsis_within_limit() {
        assert_eq!(truncated_title("12345678", 8), "12345678");
        assert_eq!(truncated_title("123456789", 8), "1234567…");
        assert_eq!(truncated_title("123456789", 8).chars().count(), 8);
    }

    #[test]
    fn snapshot_trims_title_and_detects_link() {
        let raw = RawEvent {
            id: "e1".into(),
            title: "  Sync \n".into(),
            start: NOW,
            end: NOW + HOUR,
            all_day: false,
            cancelled: false,
            calendar_title: "Work".into(),
            color: crate::theme::Color::BLUE,
            url: None,
            location: Some("Room 3".into()),
            notes: Some("Dial in: https://zoom.us/j/5".into()),
        };
        let m = MeetingEvent::from_raw(&raw);
        assert_eq!(m.title, "Sync");
        assert_eq!(m.link.unwrap().url, "https://zoom.us/j/5");
        let untitled = MeetingEvent { title: String::new(), ..MeetingEvent::from_raw(&raw) };
        assert_eq!(untitled.display_title(), "Untitled event");
    }
}
