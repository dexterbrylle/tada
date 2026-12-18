mod common;

use ai_quota::model::{Reset, ResetCredit};
use ai_quota::timefmt::*;
use common::*;

const NOW: i64 = 1_797_170_400; // 2026-12-13T14:00:00Z, 22:00 in Manila

#[test]
fn test_epochs_are_right() {
    assert_eq!(utc(1970, 1, 1, 0, 0, 0), 0);
    assert_eq!(utc(2000, 3, 1, 0, 0, 0), 951_868_800);
    assert_eq!(utc(2026, 12, 13, 14, 0, 0), NOW);
}

#[test]
fn test_local_clock_matches_the_date_command() {
    for t in [
        utc(2026, 12, 13, 14, 0, 0),
        utc(2026, 7, 15, 23, 59, 59),
        utc(2027, 1, 20, 0, 5, 0),
    ] {
        let out = std::process::Command::new("/bin/date")
            .args(["-r", &t.to_string(), "+%a|%d|%b|%H:%M"])
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let f: Vec<&str> = text.trim_end().split('|').collect();
        let l = local(t);
        assert_eq!(
            (l.weekday, l.day, l.month, l.hhmm.as_str()),
            (f[0], f[1].parse().unwrap(), f[2], f[3])
        );
    }
}

#[test]
fn rfc3339() {
    let t = utc(2026, 12, 20, 4, 13, 57);
    assert_eq!(parse_rfc3339("2026-12-20T04:13:57Z"), Some(t));
    assert_eq!(parse_rfc3339("2026-12-20T04:13:57.185Z"), Some(t));
    assert_eq!(parse_rfc3339("2026-12-20T12:13:57+08:00"), Some(t));
    assert_eq!(parse_rfc3339("2026-12-19T22:43:57-05:30"), Some(t));
    assert_eq!(parse_rfc3339("2026-12-20T12:13:57.185+08:00"), Some(t));
    assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
    for bad in ["", "tomorrow", "2026-12-20", "04:13:57Z"] {
        assert_eq!(parse_rfc3339(bad), None, "{bad:?}");
    }
}

#[test]
fn claude_when_in_the_named_zone() {
    for (text, want) in [
        ("Dec 14 at 12am (Asia/Manila)", utc(2026, 12, 13, 16, 0, 0)),
        ("Dec 14 at 12pm (Asia/Manila)", utc(2026, 12, 14, 4, 0, 0)),
        (
            "Dec 14 at 3:59pm (Asia/Manila)",
            utc(2026, 12, 14, 7, 59, 0),
        ),
        ("Dec 19 at 1am (Asia/Manila)", utc(2026, 12, 18, 17, 0, 0)),
        (
            "Dec 15 at 9am (America/New_York)",
            utc(2026, 12, 15, 14, 0, 0),
        ),
        (
            "Dec 20 at 12pm (Pacific/Kiritimati)",
            utc(2026, 12, 19, 22, 0, 0),
        ),
    ] {
        assert_eq!(parse_claude_when(text, NOW), Some(want), "{text}");
    }
}

#[test]
fn claude_when_follows_the_zones_summer_time() {
    assert_eq!(
        parse_claude_when(
            "Jul 15 at 9am (America/New_York)",
            utc(2026, 7, 10, 0, 0, 0)
        ),
        Some(utc(2026, 7, 15, 13, 0, 0))
    );
}

#[test]
fn claude_when_without_a_date() {
    // 14:00 in Manila: 4pm is two hours ahead.
    assert_eq!(
        parse_claude_when("4pm (Asia/Manila)", utc(2026, 12, 13, 6, 0, 0)),
        Some(utc(2026, 12, 13, 8, 0, 0))
    );
    // 23:00 in Manila: 1am is tomorrow.
    assert_eq!(
        parse_claude_when("1am (Asia/Manila)", utc(2026, 12, 13, 15, 0, 0)),
        Some(utc(2026, 12, 13, 17, 0, 0))
    );
}

#[test]
fn claude_when_crosses_the_year() {
    assert_eq!(
        parse_claude_when("Jan 14 at 12am (Asia/Manila)", utc(2026, 12, 28, 0, 0, 0)),
        Some(utc(2027, 1, 13, 16, 0, 0))
    );
    assert_eq!(
        parse_claude_when("Dec 31 at 11pm (Asia/Manila)", utc(2027, 1, 1, 2, 0, 0)),
        Some(utc(2026, 12, 31, 15, 0, 0))
    );
}

#[test]
fn claude_when_rejects_other_shapes_and_zones() {
    for bad in [
        "",
        "next week",
        "Dec 14 at 12am (Mars/Olympus)",
        "Dec 14 at 12am",
        "Dec 14 at 25pm (Asia/Manila)",
        "Dec 14 (Asia/Manila)",
    ] {
        assert_eq!(parse_claude_when(bad, NOW), None, "{bad:?}");
    }
}

#[test]
fn reset_text_under_a_day_is_the_exact_local_time() {
    for secs in [
        2 * 3600 + 51 * 60,
        2 * 3600 + 51 * 60 + 59,
        3 * 3600 + 5 * 60,
        3600,
        51 * 60,
        5 * 60,
        119,
        30,
        1,
        86399,
    ] {
        assert_eq!(
            reset_text(&Reset::At(NOW + secs), NOW),
            clock12(NOW + secs),
            "{secs} s"
        );
    }
    for secs in [0, -100] {
        assert_eq!(reset_text(&Reset::At(NOW + secs), NOW), "now", "{secs} s");
    }
}

/// 12-hour clock text of the local time at `t`, from the local 24-hour clock.
fn clock12(t: i64) -> String {
    let l = local(t);
    let (h, m) = l.hhmm.split_once(':').unwrap();
    let h: u32 = h.parse().unwrap();
    format!(
        "{}:{m}{}",
        (h + 11) % 12 + 1,
        if h < 12 { "am" } else { "pm" }
    )
}

#[test]
fn reset_text_from_a_day_on_is_the_local_date() {
    for t in [
        NOW + 86400,
        utc(2026, 12, 19, 12, 0, 0),
        utc(2027, 1, 20, 12, 0, 0),
    ] {
        let l = local(t);
        assert_eq!(
            reset_text(&Reset::At(t), NOW),
            format!("{} {} {}", l.weekday, l.day, l.month)
        );
    }
}

#[test]
fn reset_text_for_text_and_unknown() {
    assert_eq!(
        reset_text(&Reset::Text("in a while".into()), NOW),
        "in a while"
    );
    assert_eq!(reset_text(&Reset::Unknown, NOW), "");
}

#[test]
fn reset_tooltip_is_the_exact_local_time() {
    for t in [utc(2026, 12, 20, 1, 0, 0), utc(2026, 7, 15, 13, 7, 0)] {
        let l = local(t);
        assert_eq!(
            reset_tooltip(&Reset::At(t)),
            Some(format!(
                "Resets {} {} {} at {}",
                l.weekday, l.day, l.month, l.hhmm
            ))
        );
    }
    assert_eq!(reset_tooltip(&Reset::Unknown), None);
}

#[test]
fn local_clock_and_date() {
    for t in [NOW, utc(2026, 7, 15, 23, 59, 59), utc(2027, 1, 20, 0, 5, 0)] {
        let l = local(t);
        assert_eq!(hhmm(t), l.hhmm);
        assert_eq!(day_month(t), format!("{} {}", l.day, l.month));
    }
}

#[test]
fn reset_credit_line() {
    let t = utc(2026, 12, 26, 12, 0, 0);
    let date = format!("{} {}", local(t).day, local(t).month);
    let c = |count, expires_at| credit_text(&ResetCredit { count, expires_at });
    assert_eq!(c(1, Some(t)), format!("1 free reset, expires {date}"));
    assert_eq!(c(2, Some(t)), format!("2 free resets, expires {date}"));
    assert_eq!(c(1, None), "1 free reset");
    assert_eq!(c(2, None), "2 free resets");
}
