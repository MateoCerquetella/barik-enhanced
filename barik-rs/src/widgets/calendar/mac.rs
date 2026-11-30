//! EventKit and Foundation formatting, shared by the time, meetings and
//! countdown widgets. Called from poller threads only.

use super::logic::{DayBounds, MonthInfo, RawEvent};
use crate::theme::{rgba, Color};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_core_graphics::CGColor;
use objc2_event_kit::{EKAuthorizationStatus, EKEntityType, EKEventStatus, EKEventStore};
use objc2_foundation::{
    NSCalendar, NSCalendarOptions, NSCalendarUnit, NSDate, NSDateFormatter, NSDateFormatterStyle, NSError, NSString,
    NSTimeZone,
};

/// Authorization as both widgets care about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    NotDetermined,
    Granted,
    Denied,
    Restricted,
}

pub(crate) fn access() -> Access {
    let status = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
    match status {
        EKAuthorizationStatus::FullAccess => Access::Granted,
        EKAuthorizationStatus::NotDetermined => Access::NotDetermined,
        EKAuthorizationStatus::Denied => Access::Denied,
        _ => Access::Restricted,
    }
}

/// One event store per widget instance. EventKit stores are not thread-safe,
/// so the owner keeps it inside its poller job and never shares it.
pub(crate) struct Store(Retained<EKEventStore>);

// SAFETY: the store is moved into a single poller closure and only used there;
// poller jobs never overlap.
unsafe impl Send for Store {}

impl Store {
    pub fn new() -> Store {
        Store(unsafe { EKEventStore::new() })
    }

    /// `requestFullAccessToEvents`; `done` runs on an EventKit queue.
    pub fn request_full_access(&self, done: impl Fn() + Send + 'static) {
        let block = RcBlock::new(move |_granted: Bool, _err: *mut NSError| done());
        unsafe { self.0.requestFullAccessToEventsWithCompletion(RcBlock::as_ptr(&block)) };
    }

    /// Events overlapping `[start, end]` from every event calendar.
    /// `details` also copies URL, location and notes (meeting link detection).
    pub fn events(&self, start: f64, end: f64, details: bool) -> Vec<RawEvent> {
        unsafe {
            let from = NSDate::dateWithTimeIntervalSince1970(start);
            let to = NSDate::dateWithTimeIntervalSince1970(end);
            let calendars = self.0.calendarsForEntityType(EKEntityType::Event);
            let predicate = self.0.predicateForEventsWithStartDate_endDate_calendars(&from, &to, Some(&calendars));
            let found = self.0.eventsMatchingPredicate(&predicate);
            let mut out = Vec::with_capacity(found.count());
            for i in 0..found.count() {
                let e = found.objectAtIndex(i);
                let calendar = e.calendar();
                let (calendar_title, color) = match &calendar {
                    Some(c) => (c.title().to_string(), c.CGColor().map_or(Color::BLUE, |cg| cg_rgb(&cg))),
                    None => (String::new(), Color::BLUE),
                };
                let id = e.eventIdentifier().unwrap_or_else(|| e.calendarItemIdentifier()).to_string();
                out.push(RawEvent {
                    id,
                    title: e.title().to_string(),
                    start: e.startDate().timeIntervalSince1970(),
                    end: e.endDate().timeIntervalSince1970(),
                    all_day: e.isAllDay(),
                    cancelled: e.status() == EKEventStatus::Canceled,
                    calendar_title,
                    color,
                    url: if details { e.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()) } else { None },
                    location: if details { e.location().map(|s| s.to_string()) } else { None },
                    notes: if details { e.notes().map(|s| s.to_string()) } else { None },
                });
            }
            out
        }
    }
}

/// Swift `safeColor(from:)`: RGB components, blue for anything else.
fn cg_rgb(color: &CGColor) -> Color {
    let n = CGColor::number_of_components(Some(color));
    let p = CGColor::components(Some(color));
    if n >= 3 && !p.is_null() {
        // SAFETY: CoreGraphics guarantees `n` components behind `p`.
        let c = unsafe { std::slice::from_raw_parts(p, n) };
        rgba(c[0], c[1], c[2], 1.0)
    } else {
        Color::BLUE
    }
}

fn date(ts: f64) -> Retained<NSDate> {
    NSDate::dateWithTimeIntervalSince1970(ts)
}

pub(crate) fn now() -> f64 {
    NSDate::now().timeIntervalSince1970()
}

/// Start of today/tomorrow/the day after and the 23:59:59 query ends.
pub(crate) fn day_bounds(now_ts: f64) -> Option<DayBounds> {
    let cal = NSCalendar::currentCalendar();
    let now = date(now_ts);
    let today = cal.startOfDayForDate(&now);
    let add_day =
        |n| cal.dateByAddingUnit_value_toDate_options(NSCalendarUnit::Day, n, &today, NSCalendarOptions::empty());
    let tomorrow = add_day(1)?;
    let after = add_day(2)?;
    let eod = |d: &NSDate| {
        cal.dateBySettingHour_minute_second_ofDate_options(23, 59, 59, d, NSCalendarOptions::MatchNextTime)
    };
    Some(DayBounds {
        start_of_today: today.timeIntervalSince1970(),
        start_of_tomorrow: tomorrow.timeIntervalSince1970(),
        start_of_day_after: after.timeIntervalSince1970(),
        end_of_today: eod(&now)?.timeIntervalSince1970(),
        end_of_tomorrow: eod(&tomorrow)?.timeIntervalSince1970(),
    })
}

pub(crate) fn month_info(now_ts: f64) -> MonthInfo {
    let cal = NSCalendar::currentCalendar();
    let now = date(now_ts);
    let today = cal.component_fromDate(NSCalendarUnit::Day, &now).max(1);
    let start = cal.startOfDayForDate(&now);
    let first = cal
        .dateByAddingUnit_value_toDate_options(NSCalendarUnit::Day, 1 - today, &start, NSCalendarOptions::empty())
        .unwrap_or(start);
    let symbols = cal.shortWeekdaySymbols();
    // Swift's reference week: Sunday 2020-12-13 plus 0...6 days.
    let reference = cal.dateWithEra_year_month_day_hour_minute_second_nanosecond(1, 2020, 12, 13, 0, 0, 0, 0);
    let weekend = std::array::from_fn(|i| {
        reference
            .as_ref()
            .and_then(|r| {
                cal.dateByAddingUnit_value_toDate_options(
                    NSCalendarUnit::Day,
                    i as isize,
                    r,
                    NSCalendarOptions::empty(),
                )
            })
            .is_some_and(|d| cal.isDateInWeekend(&d))
    });
    let title_fmt = NSDateFormatter::new();
    title_fmt.setDateFormat(Some(&NSString::from_str("LLLL yyyy")));
    MonthInfo {
        title: title_fmt.stringFromDate(&now).capitalizedString().to_string(),
        days: cal.rangeOfUnit_inUnit_forDate(NSCalendarUnit::Day, NSCalendarUnit::Month, &now).length as u32,
        today: today as u32,
        first_of_month_weekday: cal.component_fromDate(NSCalendarUnit::Weekday, &first) as u32,
        first_weekday: cal.firstWeekday() as u32,
        short_symbols: (0..symbols.count()).map(|i| symbols.objectAtIndex(i).to_string()).collect(),
        weekend,
    }
}

/// `DateFormatter` with `setLocalizedDateFormatFromTemplate`, in the named
/// zone when valid, else the (auto-updating) local zone.
pub(crate) fn template_formatter(template: &str, zone: Option<&str>) -> Retained<NSDateFormatter> {
    let f = NSDateFormatter::new();
    f.setLocalizedDateFormatFromTemplate(&NSString::from_str(template));
    let tz = zone.and_then(|z| NSTimeZone::timeZoneWithName(&NSString::from_str(z)));
    f.setTimeZone(Some(&tz.unwrap_or_else(NSTimeZone::localTimeZone)));
    f
}

pub(crate) fn format(f: &NSDateFormatter, ts: f64) -> String {
    f.stringFromDate(&date(ts)).to_string()
}

pub(crate) fn style_formatter(style: NSDateFormatterStyle) -> Retained<NSDateFormatter> {
    let f = NSDateFormatter::new();
    f.setDateStyle(style);
    f
}

/// `DateFormatter.dateFormat = "MMM"` month names.
pub(crate) fn short_month_symbols() -> Vec<String> {
    let s = NSDateFormatter::new().shortMonthSymbols();
    (0..s.count()).map(|i| s.objectAtIndex(i).to_string()).collect()
}
