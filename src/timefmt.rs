use objc2::rc::autoreleasepool;
use objc2_foundation::{NSDate, NSString, NSTimeZone};

use crate::model::{Reset, ResetCredit};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let m = month as i64;
    let d = day as i64;
    let y = if m <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn floor_div(a: i64, b: i64) -> i64 {
    let q = a / b;
    if a % b != 0 && (a < 0) != (b < 0) {
        q - 1
    } else {
        q
    }
}

fn offset_of(zone: &NSTimeZone, at: i64) -> i64 {
    autoreleasepool(|_| {
        let date = NSDate::dateWithTimeIntervalSince1970(at as f64);
        zone.secondsFromGMTForDate(&date) as i64
    })
}

fn local_offset(at: i64) -> i64 {
    autoreleasepool(|_| {
        let zone = NSTimeZone::localTimeZone();
        offset_of(&zone, at)
    })
}

fn named_offset(name: &str, at: i64) -> Option<i64> {
    autoreleasepool(|_| {
        let name = NSString::from_str(name);
        let zone = NSTimeZone::timeZoneWithName(&name)?;
        Some(offset_of(&zone, at))
    })
}

/// Local civil date and time fields of a Unix timestamp.
fn local_fields(at: i64) -> (i64, u32, u32, u32, u32, u32, usize) {
    let local = at + local_offset(at);
    let days = floor_div(local, 86400);
    let secs = local - days * 86400;
    let (year, month, day) = civil_from_days(days);
    // 1970-01-01 was a Thursday.
    let weekday = ((days + 4).rem_euclid(7)) as usize;
    (
        year,
        month,
        day,
        (secs / 3600) as u32,
        (secs % 3600 / 60) as u32,
        (secs % 60) as u32,
        weekday,
    )
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn parse_u32(s: &str) -> Option<u32> {
    if !all_digits(s) {
        return None;
    }
    s.parse().ok()
}

pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let s = s.trim();
    let bytes = s.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    let (date, rest) = s.split_once(['T', 't'])?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month = parse_u32(date_parts.next()?)?;
    let day = parse_u32(date_parts.next()?)?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let (time, offset) = split_offset(rest)?;
    let mut time_parts = time.split(':');
    let hour = parse_u32(time_parts.next()?)?;
    let minute = parse_u32(time_parts.next()?)?;
    let second_text = time_parts.next()?;
    if time_parts.next().is_some() || hour > 23 || minute > 59 {
        return None;
    }
    let second = parse_u32(second_text.split('.').next()?)?;
    if second > 60 {
        return None;
    }

    let days = days_from_civil(year, month, day);
    Some(days * 86400 + hour as i64 * 3600 + minute as i64 * 60 + second as i64 - offset)
}

/// Splits "12:34:56.789+08:00" into the time text and the offset in seconds.
fn split_offset(rest: &str) -> Option<(&str, i64)> {
    if let Some(time) = rest.strip_suffix('Z').or_else(|| rest.strip_suffix('z')) {
        return Some((time, 0));
    }
    let sign_at = rest
        .char_indices()
        .rev()
        .find(|(_, c)| *c == '+' || *c == '-')
        .map(|(i, _)| i)?;
    let (time, offset_text) = rest.split_at(sign_at);
    let sign = if offset_text.starts_with('-') { -1 } else { 1 };
    let digits = &offset_text[1..];
    let (hours, minutes) = match digits.len() {
        2 => (parse_u32(digits)?, 0),
        4 => (parse_u32(&digits[..2])?, parse_u32(&digits[2..])?),
        5 => {
            let (h, m) = digits.split_once(':')?;
            (parse_u32(h)?, parse_u32(m)?)
        }
        _ => return None,
    };
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some((time, sign * (hours as i64 * 3600 + minutes as i64 * 60)))
}

fn month_index(name: &str) -> Option<u32> {
    MONTHS
        .iter()
        .position(|m| m.eq_ignore_ascii_case(name))
        .map(|i| i as u32 + 1)
}

/// Parses "12am", "3:59pm", "4pm" and "12pm" into an hour and a minute.
fn parse_clock(text: &str) -> Option<(u32, u32)> {
    let lower = text.trim().to_ascii_lowercase();
    let (rest, meridiem) = if let Some(v) = lower.strip_suffix("am") {
        (v, 0)
    } else {
        (lower.strip_suffix("pm")?, 1)
    };
    let (hour_text, minute) = match rest.split_once(':') {
        Some((h, m)) => (h, parse_u32(m)?),
        None => (rest, 0),
    };
    let hour = parse_u32(hour_text)?;
    if hour > 12 || minute > 59 {
        return None;
    }
    Some((hour % 12 + meridiem * 12, minute))
}

/// Splits "Dec 14 at 12am (Asia/Manila)" into the date text, the clock text and the zone.
fn split_claude_when(s: &str) -> Option<(&str, &str, &str)> {
    let s = s.trim();
    let open = s.rfind(" (")?;
    if !s.ends_with(')') {
        return None;
    }
    let zone = &s[open + 2..s.len() - 1];
    let before = s[..open].trim();
    match before.rsplit_once(" at ") {
        Some((date, clock)) => Some((date.trim(), clock.trim(), zone.trim())),
        None => Some(("", before, zone.trim())),
    }
}

pub fn parse_claude_when(s: &str, now: i64) -> Option<i64> {
    let (date_text, clock_text, zone) = split_claude_when(s)?;
    let (hour, minute) = parse_clock(clock_text)?;

    if date_text.is_empty() {
        // No date: the time of day nearest to now, in that zone.
        let offset = named_offset(zone, now)?;
        let days = floor_div(now + offset, 86400);
        let mut best: Option<i64> = None;
        for delta in -2i64..=2 {
            let candidate_days = days + delta;
            let naive = candidate_days * 86400 + hour as i64 * 3600 + minute as i64 * 60;
            let at = naive - named_offset(zone, naive)?;
            if best.is_none_or(|b| (at - now).abs() < (b - now).abs()) {
                best = Some(at);
            }
        }
        return best;
    }

    let (month_text, day_text) = date_text.split_once(' ')?;
    let month = month_index(month_text)?;
    let day = parse_u32(day_text)?;
    if !(1..=31).contains(&day) {
        return None;
    }

    let offset = named_offset(zone, now)?;
    let (current_year, ..) = civil_from_days(floor_div(now + offset, 86400));
    let mut best: Option<i64> = None;
    for year in [current_year - 1, current_year, current_year + 1] {
        let naive =
            days_from_civil(year, month, day) * 86400 + hour as i64 * 3600 + minute as i64 * 60;
        let at = naive - named_offset(zone, naive)?;
        if best.is_none_or(|b| (at - now).abs() < (b - now).abs()) {
            best = Some(at);
        }
    }
    best
}

pub fn reset_text(reset: &Reset, now: i64) -> String {
    match reset {
        Reset::Unknown => String::new(),
        Reset::Text(text) => text.clone(),
        Reset::At(at) => {
            let diff = at - now;
            if diff <= 0 {
                return "now".to_string();
            }
            if diff < 86400 {
                let minutes = diff / 60;
                if minutes >= 60 {
                    format!("{}h {:02}m", minutes / 60, minutes % 60)
                } else {
                    format!("{}m", minutes.max(1))
                }
            } else {
                let (_, month, day, _, _, _, weekday) = local_fields(*at);
                format!(
                    "{} {} {}",
                    WEEKDAYS[weekday],
                    day,
                    MONTHS[month as usize - 1]
                )
            }
        }
    }
}

pub fn reset_tooltip(reset: &Reset) -> Option<String> {
    match reset {
        Reset::Unknown => None,
        Reset::Text(text) => Some(format!("Resets {text}")),
        Reset::At(at) => {
            let (_, month, day, hour, minute, _, weekday) = local_fields(*at);
            Some(format!(
                "Resets {} {} {} at {:02}:{:02}",
                WEEKDAYS[weekday],
                day,
                MONTHS[month as usize - 1],
                hour,
                minute
            ))
        }
    }
}

pub fn hhmm(t: i64) -> String {
    let (_, _, _, hour, minute, _, _) = local_fields(t);
    format!("{hour:02}:{minute:02}")
}

pub fn day_month(t: i64) -> String {
    let (_, month, day, _, _, _, _) = local_fields(t);
    format!("{} {}", day, MONTHS[month as usize - 1])
}

pub fn credit_text(c: &ResetCredit) -> String {
    let noun = if c.count == 1 { "reset" } else { "resets" };
    match c.expires_at {
        Some(at) => format!("{} free {noun}, expires {}", c.count, day_month(at)),
        None => format!("{} free {noun}", c.count),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-20T04:13:57Z, the reset time in the Antigravity fixtures.
    const ANTIGRAVITY_RESET: i64 = 1_797_740_037;

    #[test]
    fn rfc3339_shapes() {
        assert_eq!(
            parse_rfc3339("2026-12-20T04:13:57Z"),
            Some(ANTIGRAVITY_RESET)
        );
        assert_eq!(
            parse_rfc3339("2026-12-20t04:13:57z"),
            Some(ANTIGRAVITY_RESET)
        );
        assert_eq!(
            parse_rfc3339("2026-12-20T12:13:57+08:00"),
            Some(ANTIGRAVITY_RESET)
        );
        assert_eq!(
            parse_rfc3339("2026-12-20T12:13:57+0800"),
            Some(ANTIGRAVITY_RESET)
        );
        assert_eq!(
            parse_rfc3339("2026-12-19T23:13:57-05:00"),
            Some(ANTIGRAVITY_RESET)
        );
        assert_eq!(
            parse_rfc3339("2026-12-20T04:13:57.123456Z"),
            Some(ANTIGRAVITY_RESET)
        );
        assert_eq!(parse_rfc3339("2026-12-20 04:13:57Z"), None);
        assert_eq!(parse_rfc3339("not a time"), None);
        assert_eq!(parse_rfc3339("2026-13-20T04:13:57Z"), None);
        assert_eq!(parse_rfc3339("2026-12-20T04:13:57"), None);
    }

    #[test]
    fn claude_when_uses_the_named_zone() {
        // Dec 14 2026 00:00 in Asia/Manila (UTC+8) is Dec 13 16:00 UTC.
        let now = parse_rfc3339("2026-12-13T02:00:00Z").unwrap();
        assert_eq!(
            parse_claude_when("Dec 14 at 12am (Asia/Manila)", now),
            parse_rfc3339("2026-12-13T16:00:00Z")
        );
        assert_eq!(
            parse_claude_when("Dec 14 at 3:59pm (Asia/Manila)", now),
            parse_rfc3339("2026-12-14T07:59:00Z")
        );
        assert_eq!(
            parse_claude_when("Dec 14 at 12pm (Asia/Manila)", now),
            parse_rfc3339("2026-12-14T04:00:00Z")
        );
        assert_eq!(
            parse_claude_when("Dec 14 at 12am (Nowhere/Land)", now),
            None
        );
        assert_eq!(parse_claude_when("Session limit: 16% consumed", now), None);
        assert_eq!(parse_claude_when("Dec 14 at 12am", now), None);
    }

    #[test]
    fn claude_when_picks_the_nearest_year() {
        // December, looking at "Dec 14": the nearest December is this one.
        let december = parse_rfc3339("2026-12-01T00:00:00Z").unwrap();
        assert_eq!(
            parse_claude_when("Dec 14 at 12am (Asia/Manila)", december),
            parse_rfc3339("2026-12-13T16:00:00Z")
        );
        // January, looking at "Dec 14": the nearest December is the one just gone.
        let january = parse_rfc3339("2027-01-05T00:00:00Z").unwrap();
        assert_eq!(
            parse_claude_when("Dec 14 at 12am (Asia/Manila)", january),
            parse_rfc3339("2026-12-13T16:00:00Z")
        );
        // Late December, looking at "Jan 2": next year's January.
        let late = parse_rfc3339("2026-12-30T00:00:00Z").unwrap();
        assert_eq!(
            parse_claude_when("Jan 2 at 12am (Asia/Manila)", late),
            parse_rfc3339("2027-01-01T16:00:00Z")
        );
    }

    #[test]
    fn claude_when_without_a_date_is_nearest() {
        let now = parse_rfc3339("2026-12-13T05:00:00Z").unwrap(); // 13:00 in Manila
                                                                  // 4pm Manila today is 3 hours away; 4pm yesterday is 21 hours away.
        assert_eq!(
            parse_claude_when("4pm (Asia/Manila)", now),
            parse_rfc3339("2026-12-13T08:00:00Z")
        );
        let now = parse_rfc3339("2026-12-13T12:00:00Z").unwrap(); // 20:00 in Manila
                                                                  // 4pm Manila today is 4 hours gone; 4pm tomorrow is 20 hours away.
        assert_eq!(
            parse_claude_when("4pm (Asia/Manila)", now),
            parse_rfc3339("2026-12-13T08:00:00Z")
        );
    }

    #[test]
    fn reset_text_counts_down() {
        let now = 1_800_000_000;
        assert_eq!(
            reset_text(&Reset::At(now + 2 * 3600 + 51 * 60), now),
            "2h 51m"
        );
        assert_eq!(
            reset_text(&Reset::At(now + 3 * 3600 + 5 * 60), now),
            "3h 05m"
        );
        assert_eq!(reset_text(&Reset::At(now + 51 * 60 + 59), now), "51m");
        assert_eq!(reset_text(&Reset::At(now + 59), now), "1m");
        assert_eq!(reset_text(&Reset::At(now + 1), now), "1m");
        assert_eq!(reset_text(&Reset::At(now), now), "now");
        assert_eq!(reset_text(&Reset::At(now - 60), now), "now");
        assert_eq!(reset_text(&Reset::Text("tomorrow".into()), now), "tomorrow");
        assert_eq!(reset_text(&Reset::Unknown, now), "");

        // 24 hours or more shows the date, never a countdown.
        let later = now + 86400;
        let text = reset_text(&Reset::At(later), now);
        let (_, month, day, ..) = local_fields(later);
        assert_eq!(
            text,
            format!(
                "{} {} {}",
                WEEKDAYS[local_fields(later).6],
                day,
                MONTHS[month as usize - 1]
            )
        );
        assert!(text.contains(' '), "{text}");
        assert!(!text.ends_with('m'), "{text}");
    }

    #[test]
    fn tooltips_and_short_dates() {
        let at = ANTIGRAVITY_RESET;
        let tooltip = reset_tooltip(&Reset::At(at)).unwrap();
        let (_, month, day, hour, minute, _, weekday) = local_fields(at);
        assert_eq!(
            tooltip,
            format!(
                "Resets {} {} {} at {:02}:{:02}",
                WEEKDAYS[weekday],
                day,
                MONTHS[month as usize - 1],
                hour,
                minute
            )
        );
        assert_eq!(
            day_month(at),
            format!("{day} {}", MONTHS[month as usize - 1])
        );
        assert_eq!(hhmm(at), format!("{hour:02}:{minute:02}"));
        assert_eq!(reset_tooltip(&Reset::Unknown), None);
        assert_eq!(
            reset_tooltip(&Reset::Text("Dec 14 at 12am".into())),
            Some("Resets Dec 14 at 12am".to_string())
        );
    }

    #[test]
    fn credit_text_singular_and_plural() {
        let at = ANTIGRAVITY_RESET;
        let date = day_month(at);
        assert_eq!(
            credit_text(&ResetCredit {
                count: 1,
                expires_at: Some(at)
            }),
            format!("1 free reset, expires {date}")
        );
        assert_eq!(
            credit_text(&ResetCredit {
                count: 2,
                expires_at: Some(at)
            }),
            format!("2 free resets, expires {date}")
        );
        assert_eq!(
            credit_text(&ResetCredit {
                count: 1,
                expires_at: None
            }),
            "1 free reset"
        );
        assert_eq!(
            credit_text(&ResetCredit {
                count: 3,
                expires_at: None
            }),
            "3 free resets"
        );
    }
}
