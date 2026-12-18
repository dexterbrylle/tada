use objc2::rc::autoreleasepool;
use objc2_foundation::{NSDate, NSString, NSTimeZone};

use crate::model::{self, Quota, Reset, ResetCredit, Row};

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

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

fn date_exists(year: i64, month: u32, day: u32) -> bool {
    (1..=days_in_month(year, month)).contains(&day)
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

/// Local civil date and time fields of a Unix timestamp.
fn local_fields(at: i64) -> (i64, u32, u32, u32, u32, u32, usize) {
    let local = at.saturating_add(local_offset(at));
    let days = floor_div(local, 86400);
    let secs = local.rem_euclid(86400);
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
    let year = date_parts.next()?;
    if year.len() != 4 {
        return None;
    }
    let year = i64::from(parse_u32(year)?);
    let month = parse_u32(date_parts.next()?)?;
    let day = parse_u32(date_parts.next()?)?;
    if date_parts.next().is_some() || !date_exists(year, month, day) {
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
    let (second_text, fraction) = match second_text.split_once('.') {
        Some((second, fraction)) => (second, Some(fraction)),
        None => (second_text, None),
    };
    let second = parse_u32(second_text)?;
    if second > 60 || fraction.is_some_and(|digits| !all_digits(digits)) {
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
    // The slices below cut by byte, which panics inside a longer character.
    if !digits.is_ascii() {
        return None;
    }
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
    if !(1..=12).contains(&hour) || minute > 59 {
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

/// The instant of a wall-clock time in a zone. The offset is looked up at the
/// instant it applies to, so a wall time near a daylight-saving change lands on
/// the right side of it. A time that occurs twice may pick either instant; a
/// skipped time settles on the instant the offset guess gives, without failing.
fn instant_of(zone: &NSTimeZone, naive: i64, guess: i64) -> i64 {
    let mut at = naive - guess;
    for _ in 0..3 {
        let next = naive - offset_of(zone, at);
        if next == at {
            break;
        }
        at = next;
    }
    at
}

pub fn parse_claude_when(s: &str, now: i64) -> Option<i64> {
    let (date_text, clock_text, zone) = split_claude_when(s)?;
    let (hour, minute) = parse_clock(clock_text)?;
    let zone = autoreleasepool(|_| NSTimeZone::timeZoneWithName(&NSString::from_str(zone)))?;
    let guess = offset_of(&zone, now);

    if date_text.is_empty() {
        // No date: the time of day nearest to now, in that zone.
        let days = floor_div(now + guess, 86400);
        let mut best: Option<i64> = None;
        for delta in -2i64..=2 {
            let candidate_days = days + delta;
            let naive = candidate_days * 86400 + hour as i64 * 3600 + minute as i64 * 60;
            let at = instant_of(&zone, naive, guess);
            if best.is_none_or(|b| (at - now).abs() < (b - now).abs()) {
                best = Some(at);
            }
        }
        return best;
    }

    let (month_text, day_text) = date_text.split_once(' ')?;
    let month = month_index(month_text)?;
    let day = parse_u32(day_text)?;
    if day > 31 {
        return None;
    }

    let (current_year, ..) = civil_from_days(floor_div(now + guess, 86400));
    let mut best: Option<i64> = None;
    for year in [current_year - 1, current_year, current_year + 1] {
        // Feb 30, or Feb 29 outside a leap year, must not roll into March.
        if !date_exists(year, month, day) {
            continue;
        }
        let naive =
            days_from_civil(year, month, day) * 86400 + hour as i64 * 3600 + minute as i64 * 60;
        let at = instant_of(&zone, naive, guess);
        if best.is_none_or(|b| (at - now).abs() < (b - now).abs()) {
            best = Some(at);
        }
    }
    best
}

/// A 24-hour clock reading as 12-hour text: "12:00am", "1:13am", "3:59pm".
fn clock12(hour: u32, minute: u32) -> String {
    let meridiem = if hour < 12 { "am" } else { "pm" };
    let hour12 = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{hour12}:{minute:02}{meridiem}")
}

pub fn reset_text(reset: &Reset, now: i64) -> String {
    match reset {
        Reset::Unknown => String::new(),
        Reset::Text(text) => text.clone(),
        Reset::At(at) => {
            let diff = at.saturating_sub(now);
            if diff <= 0 {
                return "now".to_string();
            }
            if diff < 86400 {
                let (_, _, _, hour, minute, _, _) = local_fields(*at);
                clock12(hour, minute)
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

/// Local "YYYY-MM-DD HH:MM", the form Antigravity lists conversation times in.
/// Two such strings compare in time order.
pub fn local_minute(t: i64) -> String {
    let (year, month, day, hour, minute, _, _) = local_fields(t);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

pub fn hhmm(t: i64) -> String {
    let (_, _, _, hour, minute, _, _) = local_fields(t);
    format!("{hour:02}:{minute:02}")
}

/// Third gauge caption line: why the number is what it is, or when it resets.
pub fn gauge_caption(row: &Row, now: i64) -> String {
    if row.error.is_some() {
        return "Read failed".to_string();
    }
    let Some(reading) = &row.last_good else {
        return String::new();
    };
    match &reading.quota {
        Quota::Credits(c) => {
            let reset = reset_text(&c.resets, now);
            if !reset.is_empty() {
                return reset;
            }
            match c.kind {
                model::CreditKind::Prepaid => "Prepaid",
                model::CreditKind::ApiCredits => "API credits",
                model::CreditKind::UsageCredits => "Credits",
            }
            .to_string()
        }
        Quota::Pools { .. } => model::limiting_window(&reading.quota)
            .map(|window| reset_text(&window.resets, now))
            .unwrap_or_default(),
        Quota::NoPlanLimits => String::new(),
    }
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
    fn extreme_dates_cannot_overflow() {
        assert_eq!(parse_rfc3339("9223372036854775807-01-01T00:00:00Z"), None);
        assert_eq!(reset_text(&Reset::At(i64::MIN), 1), "now");
    }

    #[test]
    fn an_offset_that_is_not_ascii_is_refused() {
        // Four bytes long, like "0800", but byte 2 is inside a character.
        assert_eq!(parse_rfc3339("2026-12-20T04:13:57+a€"), None);
        assert_eq!(parse_rfc3339("2026-12-20T04:13:57-€a"), None);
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
    fn a_date_that_does_not_exist_is_refused() {
        assert_eq!(parse_rfc3339("2026-02-30T00:00:00Z"), None);
        assert_eq!(parse_rfc3339("2025-02-29T00:00:00Z"), None);
        assert_eq!(parse_rfc3339("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(parse_rfc3339("2026-04-31T00:00:00Z"), None);
        assert_eq!(parse_rfc3339("2026-06-31T00:00:00Z"), None);
        assert_eq!(parse_rfc3339("2026-02-28T00:00:00Z"), Some(1_772_236_800));
        // A fraction must be digits.
        assert_eq!(parse_rfc3339("2026-12-20T04:13:57.abcZ"), None);
        assert_eq!(parse_rfc3339("2026-12-20T04:13:57.Z"), None);
        assert_eq!(parse_rfc3339("2026-12-20T04:13:57.1aZ"), None);
    }

    #[test]
    fn clocks_are_on_a_twelve_hour_face() {
        assert_eq!(parse_clock("12am"), Some((0, 0)));
        assert_eq!(parse_clock("12pm"), Some((12, 0)));
        assert_eq!(parse_clock("1am"), Some((1, 0)));
        assert_eq!(parse_clock("11:59pm"), Some((23, 59)));
        assert_eq!(parse_clock("0am"), None);
        assert_eq!(parse_clock("0pm"), None);
        assert_eq!(parse_clock("13pm"), None);
        assert_eq!(parse_clock("4:60pm"), None);
    }

    #[test]
    fn claude_when_handles_daylight_saving() {
        // 2026-03-08 is the US spring-forward day: 2am becomes 3am.
        let now = parse_rfc3339("2026-03-08T10:30:00Z").unwrap();
        // 4am is after the change, so it is PDT (UTC-7): 11:00Z.
        assert_eq!(
            parse_claude_when("Mar 8 at 4am (America/Los_Angeles)", now),
            parse_rfc3339("2026-03-08T11:00:00Z")
        );
        assert_eq!(
            parse_claude_when("4am (America/Los_Angeles)", now),
            parse_rfc3339("2026-03-08T11:00:00Z")
        );
        // 2026-04-04 is the evening before Sydney falls back: still AEDT (UTC+11).
        let now = parse_rfc3339("2026-04-04T06:00:00Z").unwrap();
        assert_eq!(
            parse_claude_when("Apr 4 at 8pm (Australia/Sydney)", now),
            parse_rfc3339("2026-04-04T09:00:00Z")
        );
        assert_eq!(
            parse_claude_when("8pm (Australia/Sydney)", now),
            parse_rfc3339("2026-04-04T09:00:00Z")
        );
    }

    #[test]
    fn a_skipped_wall_time_still_resolves() {
        // 2:30am never happens on 2026-03-08 in Los Angeles.
        let now = parse_rfc3339("2026-03-08T10:30:00Z").unwrap();
        assert!(parse_claude_when("Mar 8 at 2:30am (America/Los_Angeles)", now).is_some());
        assert!(parse_claude_when("2:30am (America/Los_Angeles)", now).is_some());
    }

    #[test]
    fn claude_when_skips_years_without_the_date() {
        // Feb 29 2028 00:00 in Manila (UTC+8) is 2028-02-28 16:00 UTC.
        let now = parse_rfc3339("2027-01-05T00:00:00Z").unwrap();
        assert_eq!(
            parse_claude_when("Feb 29 at 12am (Asia/Manila)", now),
            parse_rfc3339("2028-02-28T16:00:00Z")
        );
        // No candidate year has a Feb 30, so the text is not a time.
        assert_eq!(parse_claude_when("Feb 30 at 12am (Asia/Manila)", now), None);
        // A 2026-now Feb 29 has only 2025, 2026 and 2027 as candidates.
        let now = parse_rfc3339("2026-06-01T00:00:00Z").unwrap();
        assert_eq!(parse_claude_when("Feb 29 at 12am (Asia/Manila)", now), None);
    }

    #[test]
    fn clock12_covers_the_day() {
        assert_eq!(clock12(0, 0), "12:00am");
        assert_eq!(clock12(1, 13), "1:13am");
        assert_eq!(clock12(11, 59), "11:59am");
        assert_eq!(clock12(12, 0), "12:00pm");
        assert_eq!(clock12(12, 5), "12:05pm");
        assert_eq!(clock12(13, 0), "1:00pm");
        assert_eq!(clock12(15, 59), "3:59pm");
        assert_eq!(clock12(23, 59), "11:59pm");
    }

    fn local_clock(at: i64) -> String {
        let (_, _, _, hour, minute, _, _) = local_fields(at);
        clock12(hour, minute)
    }

    #[test]
    fn reset_text_is_the_exact_time() {
        let now = 1_800_000_000;
        for secs in [
            2 * 3600 + 51 * 60,
            3 * 3600 + 5 * 60,
            51 * 60 + 59,
            59,
            1,
            86399,
        ] {
            assert_eq!(
                reset_text(&Reset::At(now + secs), now),
                local_clock(now + secs),
                "{secs} s"
            );
        }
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

    const GAUGE_NOW: i64 = 1_800_000_000;

    fn caption_row(vendor: crate::model::Vendor, quota: Quota) -> Row {
        Row {
            vendor,
            last_good: Some(crate::model::Reading {
                quota,
                read_at: std::time::SystemTime::now(),
            }),
            error: None,
        }
    }

    fn gauge_pool(windows: Vec<crate::model::Window>) -> Quota {
        Quota::Pools {
            pools: vec![crate::model::Pool {
                name: None,
                windows,
            }],
            reset_credit: None,
            extra_credits: None,
        }
    }

    #[test]
    fn a_failed_gauge_says_so_even_without_a_reading() {
        use crate::model::{ProbeError, Vendor};
        let mut row = caption_row(
            Vendor::Claude,
            gauge_pool(vec![crate::model::Window {
                label: crate::model::Label::FiveHour,
                left_pct: 90,
                resets: Reset::At(GAUGE_NOW + 3600),
                in_icon: true,
            }]),
        );
        row.error = Some(ProbeError::Failed("exit 1".into()));
        assert_eq!(gauge_caption(&row, GAUGE_NOW), "Read failed");
        row.last_good = None;
        assert_eq!(gauge_caption(&row, GAUGE_NOW), "Read failed");
    }

    #[test]
    fn a_gauge_caption_reads_the_quota_kind() {
        use crate::model::Vendor;
        assert_eq!(
            gauge_caption(
                &Row {
                    vendor: Vendor::Claude,
                    last_good: None,
                    error: None
                },
                GAUGE_NOW
            ),
            ""
        );
        assert_eq!(
            gauge_caption(
                &caption_row(
                    Vendor::DeepSeek,
                    Quota::Credits(model::Credits::prepaid_usd(301, true))
                ),
                GAUGE_NOW
            ),
            "Prepaid"
        );
        assert_eq!(
            gauge_caption(&caption_row(Vendor::Codex, Quota::NoPlanLimits), GAUGE_NOW),
            ""
        );
    }

    #[test]
    fn a_credit_caption_names_the_kind_or_its_reset() {
        use crate::model::{CreditKind, Credits, Currency, Vendor};
        let credit = |kind, resets| {
            caption_row(
                Vendor::OpenCode,
                Quota::Credits(Credits {
                    remaining_cents: 3150,
                    limit_cents: Some(5000),
                    currency: Currency::Usd,
                    available: true,
                    resets,
                    kind,
                }),
            )
        };
        for (kind, text) in [
            (CreditKind::Prepaid, "Prepaid"),
            (CreditKind::ApiCredits, "API credits"),
            (CreditKind::UsageCredits, "Credits"),
        ] {
            assert_eq!(
                gauge_caption(&credit(kind, Reset::Unknown), GAUGE_NOW),
                text
            );
        }
        assert_eq!(
            gauge_caption(
                &credit(CreditKind::UsageCredits, Reset::At(GAUGE_NOW + 3600)),
                GAUGE_NOW
            ),
            local_clock(GAUGE_NOW + 3600)
        );
        assert_eq!(
            gauge_caption(
                &credit(CreditKind::UsageCredits, Reset::Text("soon".into())),
                GAUGE_NOW
            ),
            "soon"
        );
    }

    #[test]
    fn a_pool_caption_shows_the_limiting_window_reset() {
        use crate::model::{Label, Vendor, Window};
        let window = |pct, resets| Window {
            label: Label::FiveHour,
            left_pct: pct,
            resets,
            in_icon: true,
        };
        let row = caption_row(
            Vendor::Claude,
            gauge_pool(vec![window(90, Reset::At(GAUGE_NOW + 2 * 3600))]),
        );
        assert_eq!(
            gauge_caption(&row, GAUGE_NOW),
            local_clock(GAUGE_NOW + 2 * 3600)
        );

        // Two windows tie on value: the earliest reset is the one shown.
        let row = caption_row(
            Vendor::Codex,
            gauge_pool(vec![
                window(50, Reset::At(GAUGE_NOW + 7200)),
                window(50, Reset::At(GAUGE_NOW + 3600)),
            ]),
        );
        assert_eq!(
            gauge_caption(&row, GAUGE_NOW),
            local_clock(GAUGE_NOW + 3600)
        );

        let row = caption_row(Vendor::Codex, gauge_pool(vec![window(50, Reset::Unknown)]));
        assert_eq!(gauge_caption(&row, GAUGE_NOW), "");
    }
}
