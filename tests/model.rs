mod common;

use ai_quota::model::*;
use common::*;
use std::time::Duration;

const NOW: i64 = 1_797_170_400; // 2026-12-13T14:00:00Z

#[test]
fn vendors_are_in_fixed_order_with_names() {
    assert_eq!(
        Vendor::ALL,
        [
            Vendor::Claude,
            Vendor::Codex,
            Vendor::Antigravity,
            Vendor::OpenCode,
            Vendor::Omp,
            Vendor::Kimi,
            Vendor::DeepSeek,
            Vendor::Moonshot,
        ]
    );
    assert_eq!(
        Vendor::ALL.map(Vendor::name),
        [
            "Claude",
            "Codex",
            "Antigravity",
            "OpenCode",
            "OMP",
            "Kimi",
            "DeepSeek",
            "Moonshot",
        ]
    );
}

#[test]
fn label_text() {
    assert_eq!(Label::FiveHour.text(), "5-hour");
    assert_eq!(Label::Week.text(), "Week");
    assert_eq!(Label::Other("Opus".into()).text(), "Opus");
}

fn w(pct: u8, in_icon: bool) -> Window {
    window(Label::Week, pct, Reset::Unknown, in_icon)
}

#[test]
fn pool_value_is_lowest_in_icon_window() {
    assert_eq!(pool_value(&pool(vec![w(80, true), w(30, true), w(5, false)])), Some(30));
    assert_eq!(pool_value(&pool(vec![w(5, false)])), None);
    assert_eq!(pool_value(&pool(vec![])), None);
}

#[test]
fn vendor_value_is_highest_pool() {
    let q = pools(vec![pool(vec![w(0, true)]), pool(vec![w(99, true), w(95, true)])]);
    assert_eq!(vendor_value(&q), Some(95));
    assert_eq!(vendor_value(&balance(301, true)), None);
    assert_eq!(vendor_value(&Quota::NoPlanLimits), None);
    assert_eq!(vendor_value(&pools(vec![])), None);
}

#[test]
fn low_percent_is_1_to_14() {
    assert!(!is_low_pct(0));
    assert!(is_low_pct(1));
    assert!(is_low_pct(14));
    assert!(!is_low_pct(15));
    assert!(!is_low_pct(100));
}

#[test]
fn low_balance_is_under_a_dollar_or_unavailable() {
    assert!(is_low_credits(&Credits::prepaid_usd(99, true)));
    assert!(!is_low_credits(&Credits::prepaid_usd(100, true)));
    assert!(is_low_credits(&Credits::prepaid_usd(5000, false)));
    assert!(is_low_credits(&Credits::prepaid_usd(0, true)));
}

#[test]
fn stale_is_strictly_over_60_minutes() {
    let read = at(NOW);
    assert!(!is_stale(read, read));
    assert!(!is_stale(read, read + Duration::from_secs(3600)));
    assert!(is_stale(read, read + Duration::from_secs(3601)));
    assert!(!is_stale(read + Duration::from_secs(10), read));
}

#[test]
fn percent_from_fraction() {
    for (f, want) in [
        (0.0, 0),
        (1.0, 100),
        (0.904292643070221, 90),
        (0.7974429726600647, 80),
        (0.001, 1),
        (1e-9, 1),
        (0.999, 100),
        (-0.5, 0),
        (1.5, 100),
    ] {
        assert_eq!(left_from_fraction(f), Some(want), "fraction {f}");
    }
    for f in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(left_from_fraction(f), None, "fraction {f}");
    }
}

#[test]
fn percent_from_used() {
    for (used, want) in [
        (0.0, 100),
        (2.0, 98),
        (16.4, 84),
        (99.9, 1),
        (99.999, 1),
        (100.0, 0),
        (150.0, 0),
        (-10.0, 100),
    ] {
        assert_eq!(left_from_used(used), Some(want), "used {used}");
    }
    assert_eq!(left_from_used(f64::NAN), None);
    assert_eq!(left_from_used(f64::INFINITY), None);
}

#[test]
fn balances_as_text() {
    assert_eq!(money_text(301, Currency::Usd), "$3.01");
    assert_eq!(money_text(0, Currency::Usd), "$0.00");
    assert_eq!(money_text(5, Currency::Usd), "$0.05");
    assert_eq!(money_text(100, Currency::Usd), "$1.00");
    assert_eq!(money_text(12300, Currency::Usd), "$123.00");
    assert_eq!(money_text(301, Currency::Cny), "¥3.01");
}

#[test]
fn accessibility_label_joins_values() {
    let rows = [
        row(Vendor::Claude, percent(97), NOW),
        row(Vendor::Codex, percent(98), NOW),
        row(Vendor::Antigravity, percent(95), NOW),
        row(Vendor::DeepSeek, balance(301, true), NOW),
    ];
    assert_eq!(
        accessibility_label(&rows, at(NOW)),
        "Claude 97% left, Codex 98% left, Antigravity 95% left, DeepSeek $3.01 left"
    );
}

#[test]
fn accessibility_label_uses_the_best_pool() {
    let q = pools(vec![pool(vec![w(0, true)]), pool(vec![w(95, true)])]);
    assert_eq!(
        accessibility_label(&[row(Vendor::Antigravity, q, NOW)], at(NOW)),
        "Antigravity 95% left"
    );
}

#[test]
fn accessibility_label_special_states() {
    assert_eq!(accessibility_label(&[unread(Vendor::Claude)], at(NOW)), "Claude not read yet");
    assert_eq!(
        accessibility_label(&[row(Vendor::Codex, Quota::NoPlanLimits, NOW)], at(NOW)),
        "Codex API key, no plan limits"
    );
    assert_eq!(accessibility_label(&[], at(NOW)), "Tada: No supported tools found");
}

#[test]
fn accessibility_label_marks_stale_readings() {
    let read = NOW - 3601;
    assert_eq!(
        accessibility_label(&[row(Vendor::Claude, percent(97), read)], at(NOW)),
        format!("Claude 97% left, last read {}", local(read).hhmm)
    );
    assert_eq!(
        accessibility_label(&[row(Vendor::Claude, percent(97), NOW - 3600)], at(NOW)),
        "Claude 97% left"
    );
}

#[test]
fn error_line_for_each_kind() {
    let mut r = row(Vendor::Claude, percent(50), NOW);
    assert_eq!(error_line(&r), None);
    r.error = Some(ProbeError::Failed("boom".into()));
    assert_eq!(
        error_line(&r),
        Some(format!("Could not read Claude. Last read {}.", local(NOW).hhmm))
    );
    r.error = Some(ProbeError::Notice("Key is stored by a command, not supported".into()));
    assert_eq!(error_line(&r).as_deref(), Some("Key is stored by a command, not supported"));
    r.error = Some(ProbeError::NotFree("Claude reads are paused".into()));
    assert_eq!(error_line(&r).as_deref(), Some("Claude reads are paused"));

    let mut r = unread(Vendor::Antigravity);
    assert_eq!(error_line(&r), None);
    r.error = Some(ProbeError::Failed("boom".into()));
    assert_eq!(error_line(&r).as_deref(), Some("Could not read Antigravity."));
}

// ---------------------------------------------------------------- today

fn counts(sessions: u32) -> Activity {
    Activity {
        sessions,
        more: false,
        requests: None,
    }
}

#[test]
fn today_sums_fresh_counts_for_vendors_in_the_menu_in_menu_order() {
    let rows = vec![
        row(Vendor::Claude, percent(50), NOW),
        row(Vendor::Codex, percent(50), NOW),
        row(Vendor::Antigravity, percent(50), NOW),
    ];
    let activity = vec![
        (Vendor::Antigravity, counts(14), at(NOW - 60)),
        (Vendor::Claude, Activity { requests: Some(65), ..counts(6) }, at(NOW)),
        // Over an hour old: dropped.
        (Vendor::Codex, counts(5), at(NOW - 3601)),
        // Not in the menu any more: dropped.
        (Vendor::Moonshot, counts(9), at(NOW)),
    ];
    let line = today(&rows, &activity, at(NOW)).unwrap();
    assert_eq!(line.sessions, 20);
    assert!(!line.more);
    assert_eq!(
        line.vendors.iter().map(|(v, _)| *v).collect::<Vec<_>>(),
        [Vendor::Claude, Vendor::Antigravity]
    );
    assert_eq!(today(&rows, &[], at(NOW)), None);
    assert_eq!(today(&rows, &activity[2..3], at(NOW)), None);
}

#[test]
fn a_capped_count_makes_the_total_open_ended() {
    let rows = vec![row(Vendor::Codex, percent(50), NOW)];
    let activity = vec![(Vendor::Codex, Activity { more: true, ..counts(100) }, at(NOW))];
    let line = today(&rows, &activity, at(NOW)).unwrap();
    assert!(line.more);
    assert_eq!(activity_text(Vendor::Codex, &line.vendors[0].1), "100+ threads");
}

#[test]
fn activity_reads_in_each_vendors_own_words() {
    let claude = Activity { requests: Some(65), ..counts(6) };
    assert_eq!(activity_text(Vendor::Claude, &claude), "6 sessions, 65 requests");
    assert_eq!(
        activity_text(Vendor::Claude, &Activity { requests: Some(1), ..counts(1) }),
        "1 session, 1 request"
    );
    assert_eq!(activity_text(Vendor::Codex, &counts(1)), "1 thread");
    assert_eq!(activity_text(Vendor::Antigravity, &counts(0)), "0 conversations");
}
