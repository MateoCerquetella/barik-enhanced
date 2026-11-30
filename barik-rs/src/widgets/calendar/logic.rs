//! Portable calendar logic: event windows, allow/deny filtering, next-event
//! choice and the month grid. Times are seconds since 1970.

use crate::theme::Color;

/// One EventKit event, copied out of the store on the poller thread.
#[derive(Clone, Debug, PartialEq)]
pub struct RawEvent {
    pub id: String,
    pub title: String,
    pub start: f64,
    pub end: f64,
    pub all_day: bool,
    pub cancelled: bool,
    pub calendar_title: String,
    pub color: Color,
    pub url: Option<String>,
    pub location: Option<String>,
    pub notes: Option<String>,
}

/// Day boundaries from the user's calendar (DST-correct, so not `+ 86400`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DayBounds {
    pub start_of_today: f64,
    pub start_of_tomorrow: f64,
    pub start_of_day_after: f64,
    /// 23:59:59 today and tomorrow, the Swift query ends.
    pub end_of_today: f64,
    pub end_of_tomorrow: f64,
}

/// EventKit predicate semantics: the event overlaps `[from, to]`.
fn overlaps(e: &RawEvent, from: f64, to: f64) -> bool {
    e.start < to && e.end > from
}

/// Swift `allowList`/`denyList`: non-strings count as "" and only leading
/// empty entries are dropped.
pub fn calendar_list(raw: &[Option<String>]) -> Vec<String> {
    raw.iter().map(|v| v.clone().unwrap_or_default()).skip_while(String::is_empty).collect()
}

pub fn filter_events(events: Vec<RawEvent>, allow: &[String], deny: &[String]) -> Vec<RawEvent> {
    events
        .into_iter()
        .filter(|e| allow.is_empty() || allow.contains(&e.calendar_title))
        .filter(|e| deny.is_empty() || !deny.contains(&e.calendar_title))
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Agenda {
    pub next: Option<RawEvent>,
    pub today: Vec<RawEvent>,
    pub tomorrow: Vec<RawEvent>,
}

/// The three Swift `CalendarManager` queries, derived from one fetch of
/// `[start_of_today, end_of_tomorrow]` that is already filtered.
pub fn agenda(events: &[RawEvent], now: f64, d: &DayBounds) -> Agenda {
    let mut sorted = events.to_vec();
    sorted.sort_by(|a, b| a.start.total_cmp(&b.start));

    let upcoming: Vec<&RawEvent> = sorted.iter().filter(|e| overlaps(e, now, d.end_of_today)).collect();
    let next = upcoming.iter().find(|e| !e.all_day).or(upcoming.first()).map(|e| (*e).clone());

    let today =
        sorted.iter().filter(|e| overlaps(e, d.start_of_today, d.end_of_today) && e.end >= now).cloned().collect();
    let tomorrow = sorted.iter().filter(|e| overlaps(e, d.start_of_tomorrow, d.end_of_tomorrow)).cloned().collect();
    Agenda { next, today, tomorrow }
}

/// Swift `EventRow.getEventTime` minus the formatting: drops `:00` minutes.
pub fn strip_zero_minutes(s: &str) -> String {
    s.replace(":00", "")
}

/// Everything the month grid needs, read from the user's calendar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonthInfo {
    /// `"LLLL yyyy"`, capitalized.
    pub title: String,
    pub days: u32,
    pub today: u32,
    /// Weekday of the 1st, 1 = Sunday (NSCalendar numbering).
    pub first_of_month_weekday: u32,
    /// Calendar `firstWeekday`, 1 = Sunday.
    pub first_weekday: u32,
    /// `shortWeekdaySymbols`, Sunday first.
    pub short_symbols: Vec<String>,
    /// Weekend flag per weekday, Sunday first.
    pub weekend: [bool; 7],
}

impl MonthInfo {
    pub fn blanks(&self) -> u32 {
        (self.first_of_month_weekday + 7 - self.first_weekday) % 7
    }

    /// Weekday indexes (0 = Sunday) in header order.
    pub fn header_order(&self) -> [usize; 7] {
        let first = (self.first_weekday.clamp(1, 7) - 1) as usize;
        std::array::from_fn(|i| (i + first) % 7)
    }

    pub fn is_weekend_day(&self, day: u32) -> bool {
        let idx = (self.first_of_month_weekday.clamp(1, 7) - 1 + day - 1) % 7;
        self.weekend[idx as usize]
    }

    pub fn weeks(&self) -> Vec<[Option<u32>; 7]> {
        weeks(self.blanks(), self.days)
    }
}

/// Leading blanks, then the days, padded to whole weeks.
pub fn weeks(blanks: u32, days: u32) -> Vec<[Option<u32>; 7]> {
    let mut cells: Vec<Option<u32>> = (0..blanks).map(|_| None).chain((1..=days).map(Some)).collect();
    while !cells.len().is_multiple_of(7) {
        cells.push(None);
    }
    cells.chunks(7).map(|c| std::array::from_fn(|i| c[i])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: f64 = 3600.0;

    fn ev(id: &str, cal: &str, start: f64, end: f64, all_day: bool) -> RawEvent {
        RawEvent {
            id: id.into(),
            title: id.into(),
            start,
            end,
            all_day,
            cancelled: false,
            calendar_title: cal.into(),
            color: Color::BLUE,
            url: None,
            location: None,
            notes: None,
        }
    }

    fn bounds() -> DayBounds {
        DayBounds {
            start_of_today: 0.0,
            start_of_tomorrow: 24.0 * H,
            start_of_day_after: 48.0 * H,
            end_of_today: 24.0 * H - 1.0,
            end_of_tomorrow: 48.0 * H - 1.0,
        }
    }

    #[test]
    fn next_event_prefers_timed_over_all_day() {
        let events = vec![
            ev("allday", "Home", 0.0, 24.0 * H - 1.0, true),
            ev("later", "Home", 15.0 * H, 16.0 * H, false),
            ev("past", "Home", 8.0 * H, 9.0 * H, false),
            ev("soon", "Home", 11.0 * H, 12.0 * H, false),
        ];
        let a = agenda(&events, 10.0 * H, &bounds());
        assert_eq!(a.next.unwrap().id, "soon");
        let ids: Vec<&str> = a.today.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["allday", "soon", "later"]);
        assert!(a.tomorrow.is_empty());
    }

    #[test]
    fn next_event_falls_back_to_all_day() {
        let events = vec![ev("allday", "Home", 0.0, 24.0 * H - 1.0, true), ev("past", "Home", 1.0 * H, 2.0 * H, false)];
        assert_eq!(agenda(&events, 10.0 * H, &bounds()).next.unwrap().id, "allday");
    }

    #[test]
    fn multi_day_event_is_listed_today_and_tomorrow() {
        let events = vec![ev("trip", "Home", 20.0 * H, 30.0 * H, false), ev("tmrw", "Home", 33.0 * H, 34.0 * H, false)];
        let a = agenda(&events, 10.0 * H, &bounds());
        assert_eq!(a.today.len(), 1);
        let ids: Vec<&str> = a.tomorrow.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["trip", "tmrw"]);
    }

    #[test]
    fn event_ending_exactly_now_stays_in_today_but_is_not_next() {
        let events = vec![ev("ending", "Home", 9.0 * H, 10.0 * H, false)];
        let a = agenda(&events, 10.0 * H, &bounds());
        assert!(a.next.is_none());
        assert_eq!(a.today.len(), 1);
    }

    #[test]
    fn allow_and_deny_lists() {
        let events =
            vec![ev("a", "Work", 0.0, 1.0, false), ev("b", "Home", 0.0, 1.0, false), ev("c", "Boss", 0.0, 1.0, false)];
        let allowed = filter_events(events.clone(), &["Home".into(), "Boss".into()], &["Boss".into()]);
        assert_eq!(allowed.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["b"]);
        let denied = filter_events(events, &[], &["Work".into()]);
        assert_eq!(denied.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["b", "c"]);
    }

    #[test]
    fn calendar_list_drops_only_leading_empties() {
        let raw = vec![None, Some(String::new()), Some("Home".into()), None];
        assert_eq!(calendar_list(&raw), vec!["Home".to_string(), String::new()]);
    }

    #[test]
    fn strip_zero_minutes_matches_swift_replacing() {
        assert_eq!(strip_zero_minutes("9:00 AM"), "9 AM");
        assert_eq!(strip_zero_minutes("14:30"), "14:30");
        assert_eq!(strip_zero_minutes("10:00"), "10");
    }

    #[test]
    fn month_grid_with_monday_first() {
        // November 2026 starts on a Sunday; Monday-first calendars need 6 blanks.
        let m = MonthInfo { days: 30, first_of_month_weekday: 1, first_weekday: 2, ..Default::default() };
        assert_eq!(m.blanks(), 6);
        let w = m.weeks();
        assert_eq!(w.len(), 6);
        assert_eq!(w[0], [None, None, None, None, None, None, Some(1)]);
        assert_eq!(w[5], [Some(30), None, None, None, None, None, None]);
        assert_eq!(m.header_order(), [1, 2, 3, 4, 5, 6, 0]);
    }

    #[test]
    fn month_grid_with_sunday_first() {
        let m = MonthInfo { days: 28, first_of_month_weekday: 1, first_weekday: 1, ..Default::default() };
        assert_eq!(m.blanks(), 0);
        assert_eq!(m.weeks().len(), 4);
        assert_eq!(m.header_order(), [0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn weekend_days_follow_weekday_of_first() {
        let m = MonthInfo {
            days: 30,
            first_of_month_weekday: 1,
            first_weekday: 2,
            weekend: [true, false, false, false, false, false, true],
            ..Default::default()
        };
        assert!(m.is_weekend_day(1));
        assert!(!m.is_weekend_day(2));
        assert!(m.is_weekend_day(7));
        assert!(m.is_weekend_day(8));
        assert!(!m.is_weekend_day(30));
    }
}
