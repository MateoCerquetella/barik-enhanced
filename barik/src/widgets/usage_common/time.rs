//! Epoch-seconds time helpers: ISO 8601 parsing, civil-date arithmetic and
//! the few local-calendar computations the usage widgets need (via
//! `localtime_r` / `mktime`). Countdown reuses the civil-date math.

use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// `ISO8601DateFormatter` with `[.withInternetDateTime, .withFractionalSeconds]`:
/// `2025-01-02T03:04:05.678Z` or with a `+hh:mm` offset. Like Foundation, the
/// fractional part is required, so `2025-01-02T03:04:05Z` is `None`.
pub fn parse_iso8601(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    if b.len() < 21 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = s.get(r)?;
        part.bytes().all(|c| c.is_ascii_digit()).then(|| part.parse().ok())?
    };
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    if b[19] != b'.' {
        return None;
    }
    let frac_end = 20 + b[20..].iter().take_while(|c| c.is_ascii_digit()).count();
    if frac_end == 20 {
        return None;
    }
    let frac: f64 = format!("0.{}", &s[20..frac_end]).parse().ok()?;
    let offset = match &b[frac_end..] {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (h, m) = (num(frac_end + 1..frac_end + 3)?, num(frac_end + 4..frac_end + 6)?);
            if h > 23 || m > 59 {
                return None;
            }
            let o = h * 3600 + m * 60;
            if *sign == b'-' {
                -o
            } else {
                o
            }
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3600 + minute * 60 + second - offset) as f64 + frac)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// algorithm). Out-of-range months and days roll over like
/// `Calendar.date(from:)`: month 13 is next January, Feb 31 is Mar 3.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y0 = y + (m - 1).div_euclid(12);
    let m0 = (m - 1).rem_euclid(12) + 1;
    let y = if m0 <= 2 { y0 - 1 } else { y0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m0 + 9) % 12;
    let doy = (153 * mp + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468 + (d - 1)
}

/// Inverse of [`days_from_civil`]: `(year, month, day)`.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Swift `(9 - weekday) % 7` with Foundation weekdays (1 = Sunday), where
/// 0 (already Monday) means a full week ahead.
pub fn days_until_monday(weekday: i32) -> i32 {
    match (9 - weekday) % 7 {
        0 => 7,
        n => n,
    }
}

/// `DateFormatter` `"E h:mm a"` (en_US symbols) from components.
pub fn format_weekday_time(wday: i32, hour: i32, minute: i32) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let h12 = match hour % 12 {
        0 => 12,
        h => h,
    };
    let ampm = if hour < 12 { "AM" } else { "PM" };
    format!("{} {h12}:{minute:02} {ampm}", DAYS[wday.rem_euclid(7) as usize])
}

fn local_tm(epoch: f64) -> Option<libc::tm> {
    let t = epoch.floor() as libc::time_t;
    // SAFETY: tm is plain data; localtime_r only writes into it.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    ok.then_some(tm)
}

fn mk_local(mut tm: libc::tm) -> Option<f64> {
    tm.tm_isdst = -1;
    // SAFETY: mktime normalises the plain-data struct in place.
    let t = unsafe { libc::mktime(&mut tm) };
    (t != -1).then_some(t as f64)
}

/// Local `"E h:mm a"` for an epoch.
pub fn weekday_time(epoch: f64) -> String {
    match local_tm(epoch) {
        Some(tm) => format_weekday_time(tm.tm_wday, tm.tm_hour, tm.tm_min),
        None => String::new(),
    }
}

/// Start of the next Monday in local time (a week ahead on a Monday).
pub fn next_monday_start(now: f64) -> Option<f64> {
    let mut tm = local_tm(now)?;
    tm.tm_mday += days_until_monday(tm.tm_wday + 1);
    tm.tm_hour = 0;
    tm.tm_min = 0;
    tm.tm_sec = 0;
    mk_local(tm)
}

/// Midnight on the first day of next month, local time.
pub fn next_month_start(now: f64) -> Option<f64> {
    let mut tm = local_tm(now)?;
    tm.tm_mon += 1;
    tm.tm_mday = 1;
    tm.tm_hour = 0;
    tm.tm_min = 0;
    tm.tm_sec = 0;
    mk_local(tm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_internet_date_time_with_fraction() {
        assert_eq!(parse_iso8601("1970-01-01T00:00:00.000Z"), Some(0.0));
        assert_eq!(parse_iso8601("2025-09-15T17:00:00.500Z"), Some(1_757_955_600.5));
        assert_eq!(parse_iso8601("2025-09-15T19:00:00.25+02:00"), Some(1_757_955_600.25));
        assert_eq!(parse_iso8601("2025-09-15T12:30:00.123456-04:30"), Some(1_757_955_600.123456));
        assert_eq!(parse_iso8601("2024-02-29T00:00:00.0Z"), Some(1_709_164_800.0));
    }

    #[test]
    fn rejects_what_foundation_rejects() {
        assert_eq!(parse_iso8601("2025-09-15T17:00:00Z"), None);
        assert_eq!(parse_iso8601("2025-09-15T17:00:00.Z"), None);
        assert_eq!(parse_iso8601("2025-09-15 17:00:00.1Z"), None);
        assert_eq!(parse_iso8601("2025-13-15T17:00:00.1Z"), None);
        assert_eq!(parse_iso8601("2023-02-29T17:00:00.1Z"), None);
        assert_eq!(parse_iso8601("2025-09-15T17:00:00.1"), None);
        assert_eq!(parse_iso8601(""), None);
    }

    #[test]
    fn monday_offsets_match_swift() {
        assert_eq!(days_until_monday(1), 1); // Sunday
        assert_eq!(days_until_monday(2), 7); // Monday
        assert_eq!(days_until_monday(3), 6);
        assert_eq!(days_until_monday(7), 2); // Saturday
    }

    #[test]
    fn weekday_time_format() {
        assert_eq!(format_weekday_time(1, 0, 5), "Mon 12:05 AM");
        assert_eq!(format_weekday_time(5, 12, 0), "Fri 12:00 PM");
        assert_eq!(format_weekday_time(6, 23, 59), "Sat 11:59 PM");
    }

    #[test]
    fn calendar_boundaries_are_in_the_future_at_midnight() {
        let now = 1_757_955_600.0;
        let monday = next_monday_start(now).unwrap();
        let tm = local_tm(monday).unwrap();
        assert_eq!((tm.tm_wday, tm.tm_hour, tm.tm_min), (1, 0, 0));
        assert!(monday > now && monday - now <= 7.0 * 86_400.0 + 3600.0);
        let month = next_month_start(now).unwrap();
        let tm = local_tm(month).unwrap();
        assert_eq!((tm.tm_mday, tm.tm_hour, tm.tm_mon), (1, 0, local_tm(now).unwrap().tm_mon + 1));
    }
}
